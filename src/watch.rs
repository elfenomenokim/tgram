//! Live notifications are pushed. Read history only at startup and on a gap.
// watch --cache states:
// start -> open archive, read its local cursor (fresh chats use --sync paging), subscribe, ready
// catch-up -> 100-row pages until newest, pacing between pages; commit row+cursor, then print
// live -> commit NEW rows and cursor before printing; EDITED/DELETED touch only this chat
// gap -> reconnect or update gap sets repair; catch up again before reading live updates
// stop -> limit or timeout prints end; no line prints before its transaction commits
use crate::{
    Account, Error, Result,
    cli::Request,
    emit,
    network::{History, Item, Offset, Telegram},
    peer::{Chat, Info},
    read::visible,
};
use grammers_client::{message::Message, sender::UpdatesConfiguration, tl, update::Update};
use grammers_session::updates::UpdatesLike;
use serde_json::{Value, json};
use std::time::Duration;
use tokio::{sync::mpsc, task::JoinSet, time::sleep};

pub type Updates = mpsc::Receiver<UpdatesLike>;
const IDLE_CHECK: Duration = Duration::from_secs(30);
enum Push {
    Gap,
    New(Box<Message>),
    Edit(Box<Message>),
    Delete(Vec<i32>),
    Failed(Error),
}

struct Cursor {
    last: i32,
    repair: bool,
}
impl Cursor {
    fn accept(&mut self, item: Item) -> Option<Value> {
        if item.id <= self.last {
            return None;
        }
        self.last = item.id;
        item.row
    }
    async fn fill(&mut self, source: &impl History, n: usize) -> Result<Vec<Item>> {
        let page = source.page(Offset::at(self.last), n.min(100), true).await?;
        if page.next.is_some() && !page.items.iter().any(|m| m.id > self.last) {
            return Err(Error::new(
                "incomplete_history",
                "The gap cursor did not advance.",
            ));
        }
        self.repair = page.next.is_some();
        Ok(page.items)
    }
    async fn accept_cached(
        &mut self,
        db: &libsql::Connection,
        info: &Info,
        item: Item,
    ) -> Result<Option<Value>> {
        if item.id <= self.last {
            return Ok(None);
        }
        let row = item.row;
        crate::archive::cache_put(db, info, item.id, row.clone()).await?;
        self.last = item.id;
        Ok(row)
    }
}

async fn deliver(a: &Request<'_>, row: Value) -> Result<()> {
    let mut event = json!({"ok":true,"event":"message","message":row});
    crate::output::project(&mut event, a.flags);
    emit(&event)?;
    if let Some(program) = a.opt("exec") {
        use std::process::Stdio;
        use tokio::io::AsyncWriteExt;
        let mut child = tokio::process::Command::new(program)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()?;
        child
            .stdin
            .take()
            .unwrap()
            .write_all(format!("{event}\n").as_bytes())
            .await?;
        if !child.wait().await?.success() {
            return Err(Error::new("hook_failed", "Message hook failed."));
        }
    }

    Ok(())
}
impl Account<'_> {
    pub async fn watch(&self, a: &Request<'_>, chat: &Chat, mut updates: Updates) -> Result<Value> {
        let cache_db = if a.flag("cache") {
            Some(crate::archive::cache_open(self.cfg).await?)
        } else {
            None
        };
        let cache = cache_db.is_some();
        let mut poke = self.cfg.poke_stamp();
        let mut tasks = JoinSet::new();
        let (relay, rx) = mpsc::channel(128);
        let (events, mut inbox) = mpsc::channel(256);
        let signal = events.clone();
        // grammers handles protocol sequence gaps internally but does not expose
        // connection notifications in UpdateStream. Tap those before decoding.
        tasks.spawn(async move {
            while let Some(raw) = updates.recv().await {
                if matches!(
                    raw,
                    UpdatesLike::ConnectionClosed
                        | UpdatesLike::MalformedUpdates
                        | UpdatesLike::Updates(tl::enums::Updates::TooLong)
                ) && signal.send(Push::Gap).await.is_err()
                {
                    break;
                }
                if relay.send(raw).await.is_err() {
                    break;
                }
            }
        });
        let tl::enums::updates::State::State(state) =
            self.c.invoke(&tl::functions::updates::GetState {}).await?;
        self.session
            .apply_server_updates(state)
            .await
            .map_err(|_| Error::new("session_error", "Cannot update this profile session."))?;
        let mut stream = self
            .c
            .stream_updates(rx, UpdatesConfiguration { catch_up: true })
            .await
            .map_err(|_| Error::new("session_error", "Cannot start the update stream."))?;
        let room = chat.info.id;
        tasks.spawn(async move {
            loop {
                let event = match stream.next().await {
                    Ok(Update::NewMessage(m))
                        if visible(&m) && m.peer_id().bot_api_dialog_id() == Some(room) =>
                    {
                        Push::New(Box::new(m.into_inner()))
                    }
                    Ok(Update::MessageEdited(m))
                        if cache
                            && visible(&m)
                            && m.peer_id().bot_api_dialog_id() == Some(room) =>
                    {
                        Push::Edit(Box::new(m.into_inner()))
                    }
                    Ok(Update::MessageDeleted(d))
                        if cache
                            && d.channel_id().is_none_or(|c| {
                                crate::peer::CHANNEL
                                    .checked_add(c)
                                    .is_some_and(|id| id == -room)
                            }) =>
                    {
                        Push::Delete(d.messages().to_vec())
                    }
                    Ok(_) => continue,
                    Err(
                        grammers_client::InvocationError::Io(_)
                        | grammers_client::InvocationError::Dropped(_),
                    ) => {
                        sleep(Duration::from_secs(1)).await;
                        Push::Gap
                    }
                    Err(e) => {
                        let _ = events.send(Push::Failed(e.into())).await;
                        break;
                    }
                };
                if events.send(event).await.is_err() {
                    break;
                }
            }
        });
        let source = Telegram::room(self, chat);
        let mut stored = if let Some(db) = &cache_db {
            crate::archive::cache_cursor(db, self.id(), room).await?
        } else {
            0
        };
        if let Some(db) = &cache_db
            && stored == 0
            && a.after == 0
        {
            self.cfg.wait_flood().await?;
            crate::archive::cache_sync(
                db,
                &source,
                self.id(),
                &chat.info,
                crate::config::PAUSE,
                Some(&self.cfg.state.join("flood")),
            )
            .await?;
            stored = crate::archive::cache_cursor(db, self.id(), room).await?;
        }
        let last = if cache {
            let stored = stored.max(a.after);
            if stored > 0 {
                stored
            } else {
                self.cfg.wait_flood().await?;
                source
                    .page(Offset::default(), 1, false)
                    .await?
                    .items
                    .first()
                    .map_or(0, |m| m.id)
            }
        } else if a.after > 0 {
            a.after
        } else {
            self.cfg.wait_flood().await?;
            source
                .page(Offset::default(), 1, false)
                .await?
                .items
                .first()
                .map_or(0, |m| m.id)
        };
        let mut cursor = Cursor { last, repair: true };
        emit(&json!({"ok":true,"event":"ready","chat":chat.info}))?;
        let mut count = 0usize;
        let mut tick = tokio::time::interval(Duration::from_secs(1));
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        let watch = async {
            let mut delay = 1;
            let mut repair_pages = 0usize;
            while count < a.limit {
                let batch = if cursor.repair {
                    if cache && repair_pages > 0 {
                        tokio::time::sleep(crate::config::PAUSE).await;
                    }
                    self.cfg.wait_flood().await?;
                    let n = if cache { 100 } else { a.limit - count };
                    match cursor.fill(&source, n).await {
                        Ok(items) => {
                            delay = 1;
                            if cache {
                                repair_pages += 1;
                            }
                            items
                        }
                        Err(e) if e.0["code"] == "disconnected" => {
                            sleep(Duration::from_secs(delay)).await;
                            delay = (delay * 2).min(30);
                            continue;
                        }
                        Err(e) => return Err(e),
                    }
                } else {
                    repair_pages = 0;
                    let mut idle = Box::pin(sleep(IDLE_CHECK));
                    let event = loop {
                        tokio::select! {
                            msg = inbox.recv() => match msg {
                                Some(msg) => break Some(msg),
                                None => return Err(Error::new("disconnected", "Update stream closed.")),
                            },
                            _ = tick.tick() => {
                                if self.cfg.poke_changed(&mut poke) {
                                    cursor.repair = true;
                                    repair_pages = 0;
                                    break None;
                                }
                            }
                            _ = idle.as_mut() => {
                                cursor.repair = true;
                                repair_pages = 0;
                                break None;
                            }
                        }
                    };
                    let Some(event) = event else {
                        continue;
                    };
                    match event {
                        Push::Gap => {
                            cursor.repair = true;
                            repair_pages = 0;
                            continue;
                        }
                        Push::New(m) => vec![Item {
                            id: m.id(),
                            date: 0,
                            row: Some(self.row_in(&m, Some(chat))),
                        }],
                        Push::Edit(m) => {
                            if let Some(db) = &cache_db {
                                let row = self.row_in(&m, Some(chat));
                                crate::archive::cache_edit(db, &chat.info, &row).await?;
                            }
                            continue;
                        }
                        Push::Delete(ids) => {
                            if let Some(db) = &cache_db {
                                crate::archive::cache_delete(db, &chat.info, &ids).await?;
                            }
                            continue;
                        }
                        Push::Failed(e) => return Err(e),
                    }
                };
                for item in batch {
                    let row = if let Some(db) = &cache_db {
                        cursor.accept_cached(db, &chat.info, item).await?
                    } else {
                        cursor.accept(item)
                    };
                    if let Some(row) = row {
                        deliver(a, row).await?;
                        count += 1;
                        if count >= a.limit {
                            break;
                        }
                    }
                }
            }
            Ok(())
        };
        let reason = if let Some(seconds) = a.timeout {
            match tokio::time::timeout(Duration::from_secs(seconds), watch).await {
                Ok(r) => {
                    r?;
                    "limit"
                }
                Err(_) => "timeout",
            }
        } else {
            watch.await?;
            "limit"
        };
        Ok(json!({"event":"end","reason":reason,"count":count}))
    }
}

#[tokio::test]
async fn cache_watch_resumes_and_repairs_gaps_with_fake() {
    use crate::network::fake::*;
    let root = tempfile::tempdir().unwrap();
    let cfg = crate::config::Config {
        state: root.path().into(),
        ..Default::default()
    };
    let db = crate::archive::cache_open(&cfg).await.unwrap();
    let info = Info {
        id: -42,
        name: "Test".into(),
        username: None,
        own: false,
        aliases: vec![],
    };
    crate::archive::cache_put(
        &db,
        &info,
        10,
        Some(json!({"id":10,"chat_id":-42,"text":"old"})),
    )
    .await
    .unwrap();
    let mut cursor = Cursor {
        last: crate::archive::cache_cursor(&db, 7, -42).await.unwrap(),
        repair: true,
    };
    let fake = Fake::new(vec![(10, true, page([11, 12], false))]);
    let mut emitted = vec![];
    for item in cursor.fill(&fake, 100).await.unwrap() {
        if let Some(row) = cursor.accept_cached(&db, &info, item).await.unwrap() {
            emitted.push(row["id"].as_i64().unwrap());
        }
    }
    fake.done();
    assert_eq!(emitted, [11, 12]);
    assert_eq!(crate::archive::cache_cursor(&db, 7, -42).await.unwrap(), 12);

    let fake = Fake::new(vec![(12, true, page([12, 13], false))]);
    let mut cursor = Cursor {
        last: crate::archive::cache_cursor(&db, 7, -42).await.unwrap(),
        repair: true,
    };
    let mut resumed = vec![];
    for item in cursor.fill(&fake, 100).await.unwrap() {
        if let Some(row) = cursor.accept_cached(&db, &info, item).await.unwrap() {
            resumed.push(row["id"].as_i64().unwrap());
        }
    }
    fake.done();
    assert_eq!(resumed, [13]);
    assert_eq!(crate::archive::cache_cursor(&db, 7, -42).await.unwrap(), 13);

    let fake = Fake::new(vec![(13, true, page([14, 15], false))]);
    cursor.repair = true;
    let mut repaired = vec![];
    for item in cursor.fill(&fake, 100).await.unwrap() {
        if let Some(row) = cursor.accept_cached(&db, &info, item).await.unwrap() {
            repaired.push(row["id"].as_i64().unwrap());
        }
    }
    fake.done();
    assert_eq!(repaired, [14, 15]);
    let duplicate = Item {
        id: 15,
        date: 0,
        row: Some(json!({"id":15,"chat_id":-42,"text":"duplicate"})),
    };
    assert!(
        cursor
            .accept_cached(&db, &info, duplicate)
            .await
            .unwrap()
            .is_none()
    );
    let live = Item {
        id: 16,
        date: 0,
        row: Some(json!({"id":16,"chat_id":-42,"text":"live"})),
    };
    assert_eq!(
        cursor
            .accept_cached(&db, &info, live)
            .await
            .unwrap()
            .unwrap()["id"],
        16
    );
    assert_eq!(crate::archive::cache_cursor(&db, 7, -42).await.unwrap(), 16);
}

#[tokio::test]
async fn poke_catch_up_prints_once_with_fake() {
    use crate::network::fake::*;
    let root = tempfile::tempdir().unwrap();
    let cfg = crate::config::Config {
        state: root.path().into(),
        ..Default::default()
    };
    let held = cfg.watch_lock().unwrap();
    let db = crate::archive::cache_open(&cfg).await.unwrap();
    let info = Info {
        id: -42,
        name: "Test".into(),
        username: None,
        own: false,
        aliases: vec![],
    };
    crate::archive::cache_put(
        &db,
        &info,
        10,
        Some(json!({"id":10,"chat_id":-42,"text":"old"})),
    )
    .await
    .unwrap();
    let mut cursor = Cursor {
        last: crate::archive::cache_cursor(&db, 7, -42).await.unwrap(),
        repair: false,
    };
    let mut poke = cfg.poke_stamp();
    cfg.poke_watcher().unwrap();
    assert!(cfg.poke_changed(&mut poke));
    if cfg.poke_changed(&mut poke) {
        cursor.repair = true;
    }
    let fake = Fake::new(vec![(10, true, page([11], false))]);
    let mut first = vec![];
    for item in cursor.fill(&fake, 100).await.unwrap() {
        if let Some(row) = cursor.accept_cached(&db, &info, item).await.unwrap() {
            first.push(row["id"].as_i64().unwrap());
        }
    }
    fake.done();
    assert_eq!(first, [11]);

    cfg.poke_watcher().unwrap();
    assert!(cfg.poke_changed(&mut poke));
    let fake = Fake::new(vec![(11, true, page([11, 12], false))]);
    let mut second = vec![];
    for item in cursor.fill(&fake, 100).await.unwrap() {
        if let Some(row) = cursor.accept_cached(&db, &info, item).await.unwrap() {
            second.push(row["id"].as_i64().unwrap());
        }
    }
    fake.done();
    assert_eq!(second, [12]);
    assert_eq!(crate::archive::cache_cursor(&db, 7, -42).await.unwrap(), 12);
    drop(held);
}

#[tokio::test]
async fn cache_watch_failed_write_prints_nothing_and_keeps_cursor() {
    let root = tempfile::tempdir().unwrap();
    let cfg = crate::config::Config {
        state: root.path().into(),
        ..Default::default()
    };
    let db = crate::archive::cache_open(&cfg).await.unwrap();
    let info = Info {
        id: -42,
        name: "Test".into(),
        username: None,
        own: false,
        aliases: vec![],
    };
    crate::archive::cache_put(
        &db,
        &info,
        20,
        Some(json!({"id":20,"chat_id":-42,"text":"old"})),
    )
    .await
    .unwrap();
    db.execute(
        "CREATE TRIGGER fail_new BEFORE INSERT ON messages WHEN new.mid=21
         BEGIN SELECT RAISE(ABORT,'fail'); END",
        (),
    )
    .await
    .unwrap();
    let mut cursor = Cursor {
        last: crate::archive::cache_cursor(&db, 7, -42).await.unwrap(),
        repair: false,
    };
    let item = Item {
        id: 21,
        date: 0,
        row: Some(json!({"id":21,"chat_id":-42,"text":"new"})),
    };
    let mut printed = vec![];
    if let Ok(Some(row)) = cursor.accept_cached(&db, &info, item).await {
        printed.push(row);
    }
    assert!(printed.is_empty());
    assert_eq!(cursor.last, 20);
    assert_eq!(crate::archive::cache_cursor(&db, 7, -42).await.unwrap(), 20);
    let mut rows = db
        .query("SELECT count(*) FROM messages WHERE room=-42", ())
        .await
        .unwrap();
    assert_eq!(
        rows.next().await.unwrap().unwrap().get::<i64>(0).unwrap(),
        1
    );
}

#[tokio::test]
async fn idle_catch_up_prints_once_with_fake() {
    use crate::network::fake::*;
    let root = tempfile::tempdir().unwrap();
    let cfg = crate::config::Config {
        state: root.path().into(),
        ..Default::default()
    };
    let db = crate::archive::cache_open(&cfg).await.unwrap();
    let info = Info {
        id: -42,
        name: "Test".into(),
        username: None,
        own: false,
        aliases: vec![],
    };
    crate::archive::cache_put(
        &db,
        &info,
        10,
        Some(json!({"id":10,"chat_id":-42,"text":"old"})),
    )
    .await
    .unwrap();
    let mut cursor = Cursor {
        last: crate::archive::cache_cursor(&db, 7, -42).await.unwrap(),
        repair: false,
    };
    // Idle timeout sets repair; the existing catch-up page stores/prints each row once.
    let fake = Fake::new(vec![(10, true, page([11, 12], false))]);
    let mut printed = vec![];
    for item in cursor.fill(&fake, 100).await.unwrap() {
        if let Some(row) = cursor.accept_cached(&db, &info, item).await.unwrap() {
            printed.push(row["id"].as_i64().unwrap());
        }
    }
    fake.done();
    assert_eq!(printed, [11, 12]);
    let duplicate = Item {
        id: 12,
        date: 0,
        row: Some(json!({"id":12,"chat_id":-42,"text":"duplicate"})),
    };
    assert!(
        cursor
            .accept_cached(&db, &info, duplicate)
            .await
            .unwrap()
            .is_none()
    );
    assert_eq!(crate::archive::cache_cursor(&db, 7, -42).await.unwrap(), 12);
}

#[tokio::test]
async fn reconnect_uses_last_emission_and_deduplicates_overlaps() {
    use crate::network::fake::*;
    let fake = Fake::new(vec![
        (10, true, page([11, 14], true)),
        (14, true, Err(Error::new("disconnected", "fixture"))),
        (14, true, page([14, 17], false)),
    ]);
    let mut c = Cursor {
        last: 10,
        repair: true,
    };
    let mut ids = vec![];
    while c.repair {
        match c.fill(&fake, 100).await {
            Ok(batch) => {
                for item in batch {
                    if let Some(row) = c.accept(item) {
                        ids.push(row["id"].as_i64().unwrap())
                    }
                }
            }
            Err(e) => {
                assert_eq!(e.0["code"], "disconnected");
                assert_eq!(c.last, 14)
            }
        }
    }
    fake.done();
    assert!(c.accept(item(17)).is_none());
    assert_eq!(ids, [11, 14, 17]);
}
