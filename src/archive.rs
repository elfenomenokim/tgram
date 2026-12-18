//! Explicit, per-profile snapshots. A batch and its high-water mark commit together.
use crate::{
    Account, Error, Result,
    cli::Request,
    config::{Config, private},
    network::{Offset, Snapshot, Telegram},
    peer::{self, Chat, Info, Policy},
};
use libsql::{Builder, Connection, params};
use serde_json::{Value, json};
use std::{fs::OpenOptions, io::Write};

impl From<libsql::Error> for Error {
    fn from(_: libsql::Error) -> Self {
        Self::new("archive_error", "Cannot open or query the local archive.")
    }
}
async fn open(cfg: &Config, create: bool) -> Result<Connection> {
    let path = cfg.state.join("archive.sqlite");
    if !create && !path.try_exists()? {
        return Err(Error::new(
            "archive_missing",
            "Run sync for a conversation first.",
        ));
    }
    private(&path, create)?;
    let db = Builder::new_local(path).build().await?.connect()?;
    db.busy_timeout(std::time::Duration::from_secs(2))?;
    if create {
        schema(&db).await?;
    }
    Ok(db)
}

async fn schema(db: &Connection) -> Result<()> {
    db.execute_batch("CREATE TABLE IF NOT EXISTS owner (slot INTEGER PRIMARY KEY,account INTEGER NOT NULL);
        CREATE TABLE IF NOT EXISTS rooms (id INTEGER PRIMARY KEY, meta TEXT NOT NULL, last_id INTEGER NOT NULL);
        CREATE TABLE IF NOT EXISTS messages (room INTEGER NOT NULL, mid INTEGER NOT NULL, body TEXT NOT NULL,
            payload TEXT NOT NULL, UNIQUE(room,mid));
        CREATE VIRTUAL TABLE IF NOT EXISTS terms USING fts5(body,tokenize='trigram');
        CREATE TABLE IF NOT EXISTS history_edge(room INTEGER PRIMARY KEY, first_id INTEGER NOT NULL, exhausted INTEGER NOT NULL);
        CREATE TABLE IF NOT EXISTS archive_version(slot INTEGER PRIMARY KEY, version INTEGER NOT NULL);
        CREATE TABLE IF NOT EXISTS message_rev(room INTEGER NOT NULL, mid INTEGER NOT NULL, rev INTEGER NOT NULL, deleted INTEGER NOT NULL, PRIMARY KEY(room,mid));
        CREATE TRIGGER IF NOT EXISTS removed AFTER DELETE ON messages BEGIN
            DELETE FROM terms WHERE rowid=old.rowid;
        END;
        CREATE TRIGGER IF NOT EXISTS inserted AFTER INSERT ON messages BEGIN
            INSERT INTO terms(rowid,body) VALUES(new.rowid,new.body);
        END;
        CREATE TRIGGER IF NOT EXISTS updated AFTER UPDATE ON messages BEGIN
            UPDATE terms SET body=new.body WHERE rowid=new.rowid;
        END;").await?;
    Ok(())
}
async fn cursor(db: &Connection, account: i64, room: i64) -> Result<i32> {
    db.execute("INSERT OR IGNORE INTO owner VALUES (1,?)", [account])
        .await?;
    let mut owner = db
        .query("SELECT account FROM owner WHERE slot=1", ())
        .await?;
    if owner
        .next()
        .await?
        .ok_or_else(Error::usage)?
        .get::<i64>(0)?
        != account
    {
        return Err(Error::new(
            "wrong_account",
            "Choose a separate state directory for this account.",
        ));
    }
    let mut rows = db
        .query("SELECT last_id FROM rooms WHERE id=?", [room])
        .await?;
    Ok(rows
        .next()
        .await?
        .map(|r| r.get::<i32>(0))
        .transpose()?
        .unwrap_or(0))
}

#[derive(Clone, Copy, Default)]
struct Edge {
    first: i32,
    exhausted: bool,
}
async fn edge(db: &Connection, room: i64) -> Result<Edge> {
    let mut rows = db
        .query(
            "SELECT first_id,exhausted FROM history_edge WHERE room=?",
            [room],
        )
        .await?;
    if let Some(r) = rows.next().await? {
        return Ok(Edge {
            first: r.get(0)?,
            exhausted: r.get::<i32>(1)? != 0,
        });
    }
    // Archives created before older-page support already have a high-water mark.
    let mut rows = db
        .query(
            "SELECT coalesce(min(mid),0) FROM messages WHERE room=?",
            [room],
        )
        .await?;
    Ok(Edge {
        first: rows.next().await?.ok_or_else(Error::usage)?.get(0)?,
        exhausted: false,
    })
}
async fn current_version(db: &Connection) -> Result<i64> {
    let mut rows = db
        .query("SELECT version FROM archive_version WHERE slot=1", ())
        .await?;
    Ok(rows
        .next()
        .await?
        .map(|r| r.get::<i64>(0))
        .transpose()?
        .unwrap_or(0))
}
async fn bump_version(tx: &libsql::Transaction) -> Result<i64> {
    tx.execute(
        "INSERT INTO archive_version VALUES(1,1)
         ON CONFLICT(slot) DO UPDATE SET version=version+1",
        (),
    )
    .await?;
    let mut rows = tx
        .query("SELECT version FROM archive_version WHERE slot=1", ())
        .await?;
    Ok(rows.next().await?.ok_or_else(Error::usage)?.get::<i64>(0)?)
}
async fn row_rev(tx: &libsql::Transaction, room: i64, mid: i64) -> Result<Option<(i64, bool)>> {
    let mut rows = tx
        .query(
            "SELECT rev,deleted FROM message_rev WHERE room=? AND mid=?",
            params![room, mid],
        )
        .await?;
    if let Some(r) = rows.next().await? {
        Ok(Some((r.get::<i64>(0)?, r.get::<i32>(1)? != 0)))
    } else {
        Ok(None)
    }
}
#[derive(Clone, Copy)]
enum StoreMode {
    #[cfg(test)]
    Force,
    InsertNew,
    Fetch(i64),
}
#[cfg(test)]
async fn store(
    db: &Connection,
    info: &Info,
    last: i32,
    edge: Edge,
    rows: &[Value],
    removed: &[i32],
) -> Result<()> {
    store_rev(db, info, last, edge, rows, removed, StoreMode::Force).await
}
async fn store_rev(
    db: &Connection,
    info: &Info,
    last: i32,
    edge: Edge,
    rows: &[Value],
    removed: &[i32],
    mode: StoreMode,
) -> Result<()> {
    let tx = db
        .transaction_with_behavior(libsql::TransactionBehavior::Immediate)
        .await?;
    let rev = match mode {
        StoreMode::Fetch(rev) => rev,
        StoreMode::InsertNew => bump_version(&tx).await?,
        #[cfg(test)]
        StoreMode::Force => bump_version(&tx).await?,
    };
    let mut meta = json!(info);
    meta["aliases"] = json!(info.aliases);
    meta["own"] = json!(info.own);
    tx.execute(
        "INSERT INTO rooms VALUES(?,?,?) ON CONFLICT(id) DO UPDATE SET
        meta=excluded.meta,last_id=max(last_id,excluded.last_id)",
        params![info.id, meta.to_string(), last],
    )
    .await?;
    tx.execute(
        "INSERT INTO history_edge VALUES(?,?,?) ON CONFLICT(room) DO UPDATE SET
        first_id=CASE
            WHEN excluded.first_id=0 THEN history_edge.first_id
            WHEN history_edge.first_id=0 THEN excluded.first_id
            ELSE min(history_edge.first_id,excluded.first_id)
        END,
        exhausted=max(history_edge.exhausted,excluded.exhausted)",
        params![info.id, edge.first, i32::from(edge.exhausted)],
    )
    .await?;
    for id in removed {
        if let StoreMode::Fetch(fetched) = mode
            && row_rev(&tx, info.id, i64::from(*id))
                .await?
                .is_some_and(|(old, _)| old > fetched)
        {
            continue;
        }
        tx.execute(
            "DELETE FROM messages WHERE room=? AND mid=?",
            params![info.id, *id],
        )
        .await?;
        tx.execute(
            "INSERT INTO message_rev VALUES(?,?,?,1)
             ON CONFLICT(room,mid) DO UPDATE SET rev=excluded.rev,deleted=1",
            params![info.id, i64::from(*id), rev],
        )
        .await?;
    }
    for r in rows {
        let id = r["id"].as_i64().ok_or_else(Error::usage)?;
        if let Some((old, deleted)) = row_rev(&tx, info.id, id).await?
            && (deleted
                || matches!(mode, StoreMode::InsertNew)
                || matches!(mode, StoreMode::Fetch(fetched) if old > fetched))
        {
            continue;
        }
        tx.execute(
            "INSERT INTO messages VALUES(?,?,?,?) ON CONFLICT(room,mid) DO UPDATE SET
            body=excluded.body,payload=excluded.payload",
            params![
                info.id,
                id,
                r["text"].as_str().unwrap_or_default(),
                r.to_string()
            ],
        )
        .await?;
        tx.execute(
            "INSERT INTO message_rev VALUES(?,?,?,0)
             ON CONFLICT(room,mid) DO UPDATE SET rev=excluded.rev,deleted=0",
            params![info.id, id, rev],
        )
        .await?;
    }
    tx.commit().await?;
    Ok(())
}
#[derive(Clone, Copy)]
enum Mode {
    New,
    Older,
    Refresh,
}
struct Batch {
    receipt: Value,
    more: bool,
    fetched: usize,
}
async fn batch(
    db: &Connection,
    source: &impl Snapshot,
    account: i64,
    info: &Info,
    mode: Mode,
    limit: usize,
) -> Result<Value> {
    Ok(batch_page(db, source, account, info, mode, limit)
        .await?
        .receipt)
}
async fn batch_page(
    db: &Connection,
    source: &impl Snapshot,
    account: i64,
    info: &Info,
    mode: Mode,
    limit: usize,
) -> Result<Batch> {
    let mut last = cursor(db, account, info.id).await?;
    let mut edge = edge(db, info.id).await?;
    let mut rows = vec![];
    let mut removed = vec![];
    let mut more = false;
    let fetch_rev = current_version(db).await?;
    match mode {
        Mode::Refresh => {
            let mut found = db
                .query(
                    "SELECT mid FROM messages WHERE room=? ORDER BY mid DESC LIMIT ?",
                    params![info.id, i64::try_from(limit).map_err(|_| Error::usage())?],
                )
                .await?;
            let mut ids = vec![];
            while let Some(r) = found.next().await? {
                ids.push(r.get::<i32>(0)?)
            }
            drop(found);
            if !ids.is_empty() {
                let values = source.refresh(&ids).await?;
                let partial = || {
                    Error::new(
                        "incomplete_refresh",
                        "Archive unchanged: inconsistent reply.",
                    )
                };
                if values.len() != ids.len() {
                    return Err(partial());
                }
                for (id, value) in ids.into_iter().zip(values) {
                    match value {
                        Some(v) if v["chat_id"] == info.id && v["id"] == id => rows.push(v),
                        Some(_) => return Err(partial()),
                        None => removed.push(id),
                    }
                }
            }
        }
        Mode::Older if edge.exhausted => {}
        _ => {
            let newer = matches!(mode, Mode::New) && last > 0;
            let start = if newer { last } else { edge.first };
            let page = source.page(Offset::at(start), limit, newer).await?;
            more = page.next.is_some();
            if !newer {
                edge.exhausted = page.next.is_none();
            }
            for item in page.items {
                if item.id <= 0
                    || (start > 0
                        && (if newer {
                            item.id <= start
                        } else {
                            item.id >= start
                        }))
                {
                    continue;
                }
                last = last.max(item.id);
                if edge.first == 0 || item.id < edge.first {
                    edge.first = item.id
                }
                if let Some(row) = item.row {
                    rows.push(row)
                }
            }
        }
    }
    let fetched = rows.len();
    store_rev(
        db,
        info,
        last,
        edge,
        &rows,
        &removed,
        StoreMode::Fetch(fetch_rev),
    )
    .await?;
    Ok(Batch {
        receipt: json!({"chat_id":info.id,"stored":rows.len(),"cursor":last,"oldest_cursor":edge.first,
        "older_exhausted":edge.exhausted,"removed":removed.len()}),
        more,
        fetched,
    })
}
pub(crate) async fn cache_open(cfg: &Config) -> Result<Connection> {
    open(cfg, true).await
}
pub(crate) async fn cache_cursor(db: &Connection, account: i64, room: i64) -> Result<i32> {
    cursor(db, account, room).await
}
pub(crate) async fn cache_put(
    db: &Connection,
    info: &Info,
    id: i32,
    row: Option<Value>,
) -> Result<()> {
    let mut edge = edge(db, info.id).await?;
    if edge.first == 0 {
        edge.first = id;
    }
    let rows: Vec<Value> = row.into_iter().collect();
    store_rev(db, info, id, edge, &rows, &[], StoreMode::InsertNew).await
}
pub(crate) async fn cache_edit(db: &Connection, info: &Info, row: &Value) -> Result<()> {
    let id = row["id"].as_i64().ok_or_else(Error::usage)?;
    let tx = db
        .transaction_with_behavior(libsql::TransactionBehavior::Immediate)
        .await?;
    let rev = bump_version(&tx).await?;
    let changed = tx
        .execute(
            "UPDATE messages SET body=?,payload=? WHERE room=? AND mid=?",
            params![
                row["text"].as_str().unwrap_or_default(),
                row.to_string(),
                info.id,
                id
            ],
        )
        .await?;
    if changed > 0 {
        tx.execute(
            "INSERT INTO message_rev VALUES(?,?,?,0)
             ON CONFLICT(room,mid) DO UPDATE SET rev=excluded.rev,deleted=0",
            params![info.id, id, rev],
        )
        .await?;
    }
    tx.commit().await?;
    Ok(())
}
pub(crate) async fn cache_delete(db: &Connection, info: &Info, ids: &[i32]) -> Result<()> {
    let tx = db
        .transaction_with_behavior(libsql::TransactionBehavior::Immediate)
        .await?;
    let rev = bump_version(&tx).await?;
    for id in ids {
        tx.execute(
            "DELETE FROM messages WHERE room=? AND mid=?",
            params![info.id, *id],
        )
        .await?;
        tx.execute(
            "INSERT INTO message_rev VALUES(?,?,?,1)
             ON CONFLICT(room,mid) DO UPDATE SET rev=excluded.rev,deleted=1",
            params![info.id, i64::from(*id), rev],
        )
        .await?;
    }
    tx.commit().await?;
    Ok(())
}
async fn message_present(db: &Connection, room: i64, id: i32) -> Result<bool> {
    let mut rows = db
        .query(
            "SELECT 1 FROM messages WHERE room=? AND mid=?",
            params![room, id],
        )
        .await?;
    let found = rows.next().await?.is_some();
    drop(rows);
    Ok(found)
}
pub(crate) async fn cache_edit_existing(cfg: &Config, info: &Info, row: &Value) -> Result<()> {
    if !cfg.state.join("archive.sqlite").try_exists()? {
        return Ok(());
    }
    let id = row["id"].as_i64().ok_or_else(Error::usage)?;
    let id = i32::try_from(id).map_err(|_| Error::usage())?;
    let db = open(cfg, true).await?;
    if !message_present(&db, info.id, id).await? {
        return Ok(());
    }
    cache_edit(&db, info, row).await
}
pub(crate) async fn cache_delete_existing(cfg: &Config, info: &Info, ids: &[i32]) -> Result<()> {
    if !cfg.state.join("archive.sqlite").try_exists()? {
        return Ok(());
    }
    let db = open(cfg, true).await?;
    let mut existing = Vec::new();
    for &id in ids {
        if message_present(&db, info.id, id).await? {
            existing.push(id);
        }
    }
    if existing.is_empty() {
        return Ok(());
    }
    cache_delete(&db, info, &existing).await
}
impl Account<'_> {
    pub async fn sync(&self, a: &Request<'_>, out: &mut Value) -> Result<Value> {
        let mode = if a.flag("refresh") {
            Mode::Refresh
        } else if a.flag("backfill") {
            Mode::Older
        } else {
            Mode::New
        };
        let mut chats = vec![];
        if a.flag("unread") {
            let mut dialogs = self.c.iter_dialogs();
            while let Some(d) = dialogs.next().await? {
                let grammers_client::tl::enums::Dialog::Dialog(ref raw) = d.raw else {
                    continue;
                };
                let info = Info::new(&d.peer);
                if (raw.unread_count > 0 || raw.unread_mark)
                    && !peer::migrated(&d.peer)
                    && self.cfg.policy.check(&info, false).is_ok()
                {
                    chats.push(Chat {
                        info,
                        to: d.peer_ref(),
                    })
                }
            }
        } else {
            for p in &a.args {
                if !chats.is_empty() {
                    tokio::time::sleep(crate::config::PAUSE).await;
                }
                chats.push(peer::resolve(&self.c, &self.me, p, &self.cfg.policy, false).await?);
            }
        }
        let db = open(self.cfg, true).await?;
        use futures_util::{StreamExt, stream};
        let mut done = std::collections::HashSet::new();
        chats.retain(|chat| done.insert(chat.info.id));
        let concurrency = *a.flags.get_one::<u32>("parallel").unwrap() as usize;
        let keep = a.opt("keep").and_then(|n| n.parse::<i64>().ok());
        let step = crate::config::PAUSE / u32::try_from(concurrency).map_err(|_| Error::usage())?;
        let requests = stream::iter(chats.iter().enumerate())
            .then(|(i, chat)| async move {
                if i > 0 {
                    tokio::time::sleep(step).await;
                }
                chat
            })
            .map(|chat| {
                let db = &db;
                async move {
                    let source = Telegram::room(self, chat);
                    let fetched = batch(db, &source, self.id(), &chat.info, mode, a.limit).await;
                    (chat, fetched)
                }
            })
            .buffer_unordered(concurrency);
        futures_util::pin_mut!(requests);
        out["synced"] = json!([]);
        while let Some((chat, fetched)) = requests.next().await {
            out["chat"] = json!(chat.info);
            let receipts = out["synced"].as_array_mut().unwrap();
            receipts.push(fetched?);
            if let Some(n) = keep {
                let result =
                    crate::insights::retain(&db, &self.cfg.policy, Some(chat.info.id), n, false)
                        .await?;
                receipts.last_mut().unwrap()["pruned"] = result["affected"].clone();
            }
        }
        if !a.flag("unread") && done.len() == 1 {
            Ok(out["synced"][0].clone())
        } else {
            out.as_object_mut().unwrap().remove("chat");
            Ok(json!({}))
        }
    }
}

async fn coverage(db: &Connection, policy: &Policy, chat: Option<i64>) -> Result<Vec<Value>> {
    let has_edge = db
        .query(
            "SELECT 1 FROM sqlite_master WHERE type='table' AND name='history_edge'",
            (),
        )
        .await?
        .next()
        .await?
        .is_some();
    let exhausted = if has_edge {
        "coalesce((SELECT exhausted FROM history_edge WHERE room=r.id),0)"
    } else {
        "0"
    };
    let mut cur=db.query(&format!("SELECT r.meta,count(m.mid),min(m.mid),max(m.mid),r.last_id,{exhausted},
        (SELECT json_extract(payload,'$.time') FROM messages WHERE room=r.id ORDER BY mid ASC LIMIT 1),
        (SELECT json_extract(payload,'$.time') FROM messages WHERE room=r.id ORDER BY mid DESC LIMIT 1)
        FROM rooms r LEFT JOIN messages m ON r.id=m.room WHERE ?1 IS NULL OR r.id=?1 GROUP BY r.id ORDER BY r.id"),
        params![chat]).await?;
    let mut rooms = vec![];
    while let Some(r) = cur.next().await? {
        let info: Info = serde_json::from_str(r.get_str(0)?).map_err(|_| Error::usage())?;
        if policy.check(&info, false).is_err() {
            continue;
        }
        rooms.push(json!({"chat_id":info.id,"count":r.get::<i64>(1)?,
            "oldest_id":r.get::<Option<i32>>(2)?,"newest_id":r.get::<Option<i32>>(3)?,
            "cursor":r.get::<i32>(4)?,"older_exhausted":r.get::<i32>(5)?!=0,
            "oldest_time":r.get::<Option<String>>(6)?,"newest_time":r.get::<Option<String>>(7)?}));
    }
    Ok(rooms)
}

async fn query(db: &Connection, s: &str, chat: Option<i64>) -> Result<libsql::Rows> {
    // Trigrams cannot match a one- or two-character word. Keep those queries literal.
    let (clause, q) = if s.chars().count() >= 3 {
        (
            "m.rowid IN (SELECT rowid FROM terms WHERE terms MATCH ?1)",
            format!("\"{}\"", s.replace('"', "\"\"")),
        )
    } else {
        ("instr(m.body,?1)>0", s.to_string())
    };
    Ok(db.query(&format!("SELECT m.payload,r.meta FROM messages m JOIN rooms r ON r.id=m.room
        WHERE {clause} AND (?2 IS NULL OR m.room=?2) ORDER BY json_extract(m.payload,'$.time') DESC,m.mid DESC"),params![q,chat]).await?)
}

const SYNC_PAGE: usize = 100;
const SYNC_MAX_PAGES: usize = 20;
struct SyncProgress {
    fetched: usize,
    complete: bool,
    backward: bool,
    older_complete: bool,
}
async fn sync_pages(
    db: &Connection,
    source: &impl Snapshot,
    account: i64,
    info: &Info,
    pace: std::time::Duration,
    flood: Option<&std::path::Path>,
) -> Result<SyncProgress> {
    let fresh = cursor(db, account, info.id).await? == 0;
    let mut pages = 0;
    let mut fetched = 0;
    loop {
        if let Some(flood) = flood {
            crate::config::wait_flood_path(flood).await?;
        }
        if pages > 0 && !pace.is_zero() {
            tokio::time::sleep(pace).await;
        }
        let mode = if fresh && pages > 0 {
            Mode::Older
        } else {
            Mode::New
        };
        let page = batch_page(db, source, account, info, mode, SYNC_PAGE).await?;
        fetched += page.fetched;
        pages += 1;
        if !page.more || pages == SYNC_MAX_PAGES {
            return Ok(SyncProgress {
                fetched,
                complete: !page.more,
                backward: fresh,
                older_complete: edge(db, info.id).await?.exhausted,
            });
        }
    }
}
fn with_sync(mut answer: Value, progress: &SyncProgress, peer: &str) -> Value {
    let mut sync = json!({"fetched":progress.fetched,"complete":progress.complete,
        "older_complete":progress.older_complete});
    let mut notes = vec![];
    if !progress.complete {
        if progress.backward {
            notes.push(format!(
                "Run tgram sync {peer} --backfill to fetch older history."
            ));
        } else {
            notes.push(format!("Run tgram sync {peer} to fetch newer messages."));
        }
    }
    if !progress.older_complete {
        let backfill = format!("Run tgram sync {peer} --backfill to fetch older history.");
        if !notes.contains(&backfill) {
            notes.push(backfill);
        }
    }
    if !notes.is_empty() {
        sync["note"] = json!(notes.join(" "));
    }
    answer["sync"] = sync;
    answer
}
pub(crate) async fn cache_sync(
    db: &Connection,
    source: &impl Snapshot,
    account: i64,
    info: &Info,
    pace: std::time::Duration,
    flood: Option<&std::path::Path>,
) -> Result<()> {
    sync_pages(db, source, account, info, pace, flood).await?;
    Ok(())
}
impl Account<'_> {
    pub async fn synced_local(&self, a: &Request<'_>) -> Result<Value> {
        let peer = a.peer.as_deref().ok_or_else(Error::usage)?;
        let chat = peer::resolve(&self.c, &self.me, peer, &self.cfg.policy, false).await?;
        let progress = {
            let db = open(self.cfg, true).await?;
            let source = Telegram::room(self, &chat);
            sync_pages(
                &db,
                &source,
                self.id(),
                &chat.info,
                crate::config::PAUSE,
                Some(&self.cfg.state.join("flood")),
            )
            .await?
        };
        let answer = local_chat(self.cfg, a, Some(chat.info.id)).await?;
        Ok(with_sync(answer, &progress, peer))
    }
}

pub async fn local(cfg: &Config, a: &Request<'_>) -> Result<Value> {
    let chat = a.peer.as_ref().and_then(|s| s.parse().ok());
    local_chat(cfg, a, chat).await
}

async fn local_chat(cfg: &Config, a: &Request<'_>, chat: Option<i64>) -> Result<Value> {
    let pattern = if a.flag("regex") {
        Some(crate::insights::pattern(&a.args[0])?)
    } else {
        None
    };
    let db = open(cfg, false).await?;
    if a.name == "prune" {
        let preview = a.flag("dry-run");
        if !preview {
            schema(&db).await?;
        }
        let keep = a
            .opt("keep")
            .and_then(|v| v.parse().ok())
            .ok_or_else(Error::usage)?;
        return crate::insights::retain(&db, &cfg.policy, chat, keep, preview).await;
    }
    let snapshot = db.transaction().await?;
    if matches!(a.name, "top" | "timeline") {
        return crate::insights::aggregate(&snapshot, &cfg.policy, a, chat).await;
    }
    let export = a.name == "export";
    let term = if export || pattern.is_some() {
        ""
    } else {
        &a.args[0]
    };
    let mut rows = query(&snapshot, term, chat).await?;
    let mut file = if export {
        let mut opts = OpenOptions::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        Some(opts.write(true).create_new(true).open(&a.args[0])?)
    } else {
        None
    };
    let mut found = Vec::with_capacity(if export { 0 } else { a.limit });
    let mut n = 0usize;
    let mut cached: Option<(String, Info, bool)> = None;
    while let Some(row) = rows.next().await? {
        let metadata = row.get_str(1)?;
        if cached.as_ref().is_none_or(|(s, ..)| s != metadata) {
            let info: Info = serde_json::from_str(metadata).map_err(|_| Error::usage())?;
            let allowed = cfg.policy.check(&info, false).is_ok();
            cached = Some((metadata.to_owned(), info, allowed));
        }
        let (_, info, allowed) = cached.as_ref().unwrap();
        if !allowed {
            continue;
        }
        let mut v: Value = serde_json::from_str(row.get_str(0)?).map_err(|_| Error::usage())?;
        if pattern
            .as_ref()
            .is_some_and(|re| !re.is_match(v["text"].as_str().unwrap_or_default()))
        {
            continue;
        }
        if let Some(f) = &mut file {
            if a.opt("format") == Some("markdown") {
                writeln!(
                    f,
                    "## {} · {} / {}\n",
                    v["time"].as_str().unwrap_or_default(),
                    info.id,
                    v["id"]
                )?;
                for line in v["text"].as_str().unwrap_or_default().lines() {
                    writeln!(f, "    {line}")?;
                }
                writeln!(f)?;
            } else {
                writeln!(f, "{v}")?;
            }
            n += 1;
        } else {
            v["chat_name"] = json!(info.name);
            found.push(v);
            if found.len() == a.limit {
                break;
            }
        }
    }
    if let Some(f) = file {
        f.sync_all()?;
        Ok(json!({"exported":n,"path":a.args[0]}))
    } else {
        drop(rows);
        let coverage = coverage(&snapshot, &cfg.policy, chat).await?;
        let mut result = Value::Object(serde_json::Map::new());
        result["messages"] = Value::Array(found);
        result["coverage"] = Value::Array(coverage);
        Ok(result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn analysis_and_prune_apply_policy_and_do_not_skip_backfill() {
        let root = tempfile::tempdir().unwrap();
        let mut cfg = Config {
            state: root.path().into(),
            ..Default::default()
        };
        cfg.policy.block.push("-41".into());
        let db = open(&cfg, true).await.unwrap();
        for room in [-41, -42] {
            let info = Info {
                id: room,
                name: "Sample".into(),
                username: None,
                own: false,
                aliases: vec![],
            };
            let rows=(1..=3).map(|n|json!({"id":n,"chat_id":room,"sender_id":if n==3{12}else{9},"text":format!("메모 {n}"),
                "time":format!("2030-01-01T0{n}:00:00+00:00")})).collect::<Vec<_>>();
            store(
                &db,
                &info,
                3,
                Edge {
                    first: 1,
                    exhausted: true,
                },
                &rows,
                &[],
            )
            .await
            .unwrap();
        }
        let run = async |args: &[&str]| {
            let root = crate::cli::cli()
                .try_get_matches_from(std::iter::once("tgram").chain(args.iter().copied()))
                .unwrap();
            local(&cfg, &Request::parse(&root, &cfg).unwrap())
                .await
                .unwrap()
        };
        let v = run(&["find", "^메모 [23]$", "--regex"]).await;
        assert_eq!(v["messages"].as_array().unwrap().len(), 2);
        assert_eq!(v["coverage"].as_array().unwrap().len(), 1);
        assert_eq!(
            run(&["top"]).await["senders"][0],
            json!({"sender_id":9,"count":2})
        );
        assert_eq!(run(&["timeline"]).await["timeline"][0]["count"], 3);
        assert_eq!(
            run(&["timeline", "--by", "hour"]).await["timeline"]
                .as_array()
                .unwrap()
                .len(),
            3
        );
        assert_eq!(
            run(&["prune", "--keep", "1", "--dry-run"]).await["affected"],
            2
        );
        assert_eq!(run(&["find", "메모"]).await["coverage"][0]["count"], 3);
        assert_eq!(run(&["prune", "--keep", "1", "--yes"]).await["affected"], 2);
        assert_eq!(run(&["find", "메모 1"]).await["messages"], json!([]));
        assert_eq!(edge(&db, -42).await.unwrap().first, 3);
        assert!(!edge(&db, -42).await.unwrap().exhausted);
        assert_eq!(edge(&db, -41).await.unwrap().first, 1);
    }
    #[tokio::test]
    async fn resume_backfill_refresh_and_coverage() {
        use crate::network::fake::*;
        let db = Builder::new_local(":memory:")
            .build()
            .await
            .unwrap()
            .connect()
            .unwrap();
        schema(&db).await.unwrap();
        let info = Info {
            id: -42,
            name: "Test".into(),
            username: None,
            own: false,
            aliases: vec![],
        };
        let mut fake = Fake::new(vec![
            (0, false, page([11, 10], true)),
            (10, false, Err(Error::new("disconnected", "fixture"))),
            (10, false, page([9, 7], false)),
            (11, true, page([12], false)),
        ]);
        for (mode, ok) in [
            (Mode::New, true),
            (Mode::Older, false),
            (Mode::Older, true),
            (Mode::Older, true),
            (Mode::New, true),
        ] {
            assert_eq!(batch(&db, &fake, 3, &info, mode, 2).await.is_ok(), ok)
        }
        fake.done();
        let mut policy = Policy::default();
        let v = coverage(&db, &policy, None).await.unwrap();
        assert_eq!(v[0]["oldest_id"], 7);
        assert_eq!(v[0]["count"], 5);
        assert_eq!(v[0]["older_exhausted"], true);
        fake.refresh = vec![None];
        assert!(batch(&db, &fake, 3, &info, Mode::Refresh, 2).await.is_err());
        assert_eq!(coverage(&db, &policy, None).await.unwrap()[0]["count"], 5);
        fake.refresh = vec![None, Some(json!({"id":11,"chat_id":-42,"text":"updated"}))];
        let receipt = batch(&db, &fake, 3, &info, Mode::Refresh, 2).await.unwrap();
        assert_eq!(receipt["removed"], 1);
        assert_eq!(receipt["cursor"], 12);
        for (s, present) in [
            ("message12", false),
            ("message11", false),
            ("updated", true),
        ] {
            assert_eq!(
                query(&db, s, None)
                    .await
                    .unwrap()
                    .next()
                    .await
                    .unwrap()
                    .is_some(),
                present
            );
        }
        policy.block.push("-42".into());
        assert!(coverage(&db, &policy, None).await.unwrap().is_empty());
    }
    #[tokio::test]
    async fn sync_pages_fetches_all_new_messages_and_reports_cap() {
        use crate::network::fake::*;
        let db = Builder::new_local(":memory:")
            .build()
            .await
            .unwrap()
            .connect()
            .unwrap();
        schema(&db).await.unwrap();
        let info = Info {
            id: -42,
            name: "Test".into(),
            username: None,
            own: false,
            aliases: vec![],
        };
        store(
            &db,
            &info,
            10,
            Edge {
                first: 10,
                exhausted: false,
            },
            &[json!({"id":10,"chat_id":-42,"text":"old"})],
            &[],
        )
        .await
        .unwrap();
        let calls = vec![
            (10, true, page(11..=110, true)),
            (110, true, page(111..=210, true)),
            (210, true, page(211..=260, false)),
        ];
        let fake = Fake::new(calls);
        let progress = sync_pages(&db, &fake, 7, &info, std::time::Duration::ZERO, None)
            .await
            .unwrap();
        fake.done();
        assert_eq!(progress.fetched, 250);
        assert!(progress.complete);
        assert!(!progress.older_complete);
        let answer = with_sync(json!({"messages":[]}), &progress, "me");
        assert_eq!(answer["sync"]["complete"], true);
        assert_eq!(answer["sync"]["older_complete"], false);
        assert_eq!(
            answer["sync"]["note"],
            "Run tgram sync me --backfill to fetch older history."
        );
        let rows = coverage(&db, &Policy::default(), None).await.unwrap();
        assert_eq!(rows[0]["count"], 251);
        assert_eq!(rows[0]["cursor"], 260);
        let capped = with_sync(
            json!({"messages":[]}),
            &SyncProgress {
                fetched: 250,
                complete: false,
                backward: false,
                older_complete: false,
            },
            "me",
        );
        assert_eq!(capped["sync"]["fetched"], 250);
        assert_eq!(capped["sync"]["complete"], false);
        assert_eq!(capped["sync"]["older_complete"], false);
        let note = capped["sync"]["note"].as_str().unwrap();
        assert!(note.contains("Run tgram sync me to fetch newer messages."));
        assert!(note.contains("tgram sync me --backfill"));

        let mut cap_calls = vec![];
        let mut start = 260;
        for _ in 0..20 {
            cap_calls.push((start, true, page(start + 1..=start + 100, true)));
            start += 100;
        }
        let fake = Fake::new(cap_calls);
        let progress = sync_pages(&db, &fake, 7, &info, std::time::Duration::ZERO, None)
            .await
            .unwrap();
        fake.done();
        assert_eq!(progress.fetched, 2000);
        assert!(!progress.complete);
        let answer = with_sync(json!({}), &progress, "me");
        assert_eq!(answer["sync"]["complete"], false);
        assert!(
            answer["sync"]["note"]
                .as_str()
                .unwrap()
                .contains("tgram sync me")
        );
    }
    #[tokio::test]
    async fn sync_pages_fresh_chat_walks_backwards_and_keeps_pages_on_error() {
        use crate::network::fake::*;
        let db = Builder::new_local(":memory:")
            .build()
            .await
            .unwrap()
            .connect()
            .unwrap();
        schema(&db).await.unwrap();
        let info = Info {
            id: -42,
            name: "Test".into(),
            username: None,
            own: false,
            aliases: vec![],
        };
        let fake = Fake::new(vec![
            (0, false, page(151..=250, true)),
            (151, false, page(51..=150, true)),
            (51, false, page(1..=50, false)),
        ]);
        let progress = sync_pages(&db, &fake, 7, &info, std::time::Duration::ZERO, None)
            .await
            .unwrap();
        fake.done();
        assert_eq!(progress.fetched, 250);
        assert!(progress.complete);
        assert!(progress.backward);
        assert!(progress.older_complete);
        let rows = coverage(&db, &Policy::default(), None).await.unwrap();
        assert_eq!(rows[0]["count"], 250);
        assert_eq!(rows[0]["oldest_id"], 1);
        assert_eq!(rows[0]["cursor"], 250);
        assert_eq!(rows[0]["older_exhausted"], true);

        let fake = Fake::new(vec![
            (250, true, page(251..=350, true)),
            (350, true, Err(Error::new("disconnected", "fixture"))),
        ]);
        assert!(
            sync_pages(&db, &fake, 7, &info, std::time::Duration::ZERO, None)
                .await
                .is_err()
        );
        fake.done();
        let rows = coverage(&db, &Policy::default(), None).await.unwrap();
        assert_eq!(rows[0]["count"], 350);
        assert_eq!(rows[0]["cursor"], 350);
    }
    #[tokio::test]
    async fn second_sync_reports_older_incomplete_and_stale_writer_cannot_win() {
        let root = tempfile::tempdir().unwrap();
        let cfg = Config {
            state: root.path().into(),
            ..Default::default()
        };
        let db = open(&cfg, true).await.unwrap();
        let info = Info {
            id: -42,
            name: "Test".into(),
            username: None,
            own: false,
            aliases: vec![],
        };
        let done = with_sync(
            json!({"messages":[]}),
            &SyncProgress {
                fetched: 2000,
                complete: true,
                backward: false,
                older_complete: false,
            },
            "me",
        );
        assert_eq!(done["sync"]["complete"], true);
        assert_eq!(done["sync"]["older_complete"], false);
        assert_eq!(
            done["sync"]["note"],
            "Run tgram sync me --backfill to fetch older history."
        );

        let stale_db = open(&cfg, false).await.unwrap();
        cache_put(
            &db,
            &info,
            10,
            Some(json!({"id":10,"chat_id":-42,"text":"one"})),
        )
        .await
        .unwrap();
        let stale = current_version(&stale_db).await.unwrap();
        cache_edit(&db, &info, &json!({"id":10,"chat_id":-42,"text":"edited"}))
            .await
            .unwrap();
        store_rev(
            &stale_db,
            &info,
            4,
            Edge {
                first: 10,
                exhausted: false,
            },
            &[json!({"id":10,"chat_id":-42,"text":"one"})],
            &[],
            StoreMode::Fetch(stale),
        )
        .await
        .unwrap();
        assert_eq!(cursor(&db, 7, -42).await.unwrap(), 10);
        let mut rows = query(&db, "edited", None).await.unwrap();
        assert!(rows.next().await.unwrap().is_some());
        assert!(
            query(&db, "one", None)
                .await
                .unwrap()
                .next()
                .await
                .unwrap()
                .is_none()
        );
        drop(rows);

        cache_delete(&db, &info, &[10]).await.unwrap();
        store_rev(
            &stale_db,
            &info,
            3,
            Edge {
                first: 10,
                exhausted: false,
            },
            &[json!({"id":10,"chat_id":-42,"text":"one"})],
            &[],
            StoreMode::Fetch(stale),
        )
        .await
        .unwrap();
        assert_eq!(cursor(&db, 7, -42).await.unwrap(), 10);
        let mut rows = query(&db, "", Some(-42)).await.unwrap();
        assert!(rows.next().await.unwrap().is_none());
        let mut pragma = db.query("PRAGMA busy_timeout", ()).await.unwrap();
        assert_eq!(
            pragma.next().await.unwrap().unwrap().get::<i64>(0).unwrap(),
            2000
        );
    }
    #[tokio::test]
    async fn own_archive_helpers_only_change_existing_rows_and_keep_cursor() {
        let root = tempfile::tempdir().unwrap();
        let cfg = Config {
            state: root.path().into(),
            ..Default::default()
        };
        let db = cache_open(&cfg).await.unwrap();
        let info = Info {
            id: -42,
            name: "Test".into(),
            username: None,
            own: false,
            aliases: vec![],
        };
        cache_put(
            &db,
            &info,
            10,
            Some(json!({"id":10,"chat_id":-42,"text":"old"})),
        )
        .await
        .unwrap();
        assert_eq!(cache_cursor(&db, 7, -42).await.unwrap(), 10);
        let before = current_version(&db).await.unwrap();
        cache_edit_existing(
            &cfg,
            &info,
            &json!({"id":99,"chat_id":-42,"text":"not archived"}),
        )
        .await
        .unwrap();
        assert_eq!(current_version(&db).await.unwrap(), before);
        cache_delete_existing(&cfg, &info, &[98]).await.unwrap();
        assert_eq!(current_version(&db).await.unwrap(), before);

        cache_edit_existing(&cfg, &info, &json!({"id":10,"chat_id":-42,"text":"edited"}))
            .await
            .unwrap();
        let text = {
            let mut rows = query(&db, "edited", None).await.unwrap();
            let found = rows.next().await.unwrap().is_some();
            drop(rows);
            found
        };
        assert!(text);
        assert_eq!(cache_cursor(&db, 7, -42).await.unwrap(), 10);

        let held = cfg.watch_lock().unwrap();
        cache_delete_existing(&cfg, &info, &[10]).await.unwrap();
        let mut rows = db
            .query("SELECT count(*) FROM messages WHERE room=-42", ())
            .await
            .unwrap();
        assert_eq!(
            rows.next().await.unwrap().unwrap().get::<i64>(0).unwrap(),
            0
        );
        drop(rows);
        assert_eq!(cache_cursor(&db, 7, -42).await.unwrap(), 10);
        drop(held);
        drop(db);

        let root = tempfile::tempdir().unwrap();
        let missing = Config {
            state: root.path().into(),
            ..Default::default()
        };
        let info = Info {
            id: -42,
            name: "Test".into(),
            username: None,
            own: false,
            aliases: vec![],
        };
        cache_edit_existing(
            &missing,
            &info,
            &json!({"id":10,"chat_id":-42,"text":"edited"}),
        )
        .await
        .unwrap();
        cache_delete_existing(&missing, &info, &[10]).await.unwrap();
        assert!(!missing.state.join("archive.sqlite").try_exists().unwrap());
    }

    #[tokio::test]
    async fn cache_edit_and_delete_only_touch_one_chat() {
        let db = Builder::new_local(":memory:")
            .build()
            .await
            .unwrap()
            .connect()
            .unwrap();
        schema(&db).await.unwrap();
        let info = |id| Info {
            id,
            name: "Test".into(),
            username: None,
            own: false,
            aliases: vec![],
        };
        for room in [-42, -43] {
            cache_put(
                &db,
                &info(room),
                5,
                Some(json!({"id":5,"chat_id":room,"text":"before"})),
            )
            .await
            .unwrap();
        }
        cache_edit(
            &db,
            &info(-42),
            &json!({"id":5,"chat_id":-42,"text":"after"}),
        )
        .await
        .unwrap();
        let mut rows = query(&db, "after", None).await.unwrap();
        let row = rows.next().await.unwrap().unwrap();
        assert_eq!(
            serde_json::from_str::<Value>(row.get_str(0).unwrap()).unwrap()["text"],
            "after"
        );
        assert!(rows.next().await.unwrap().is_none());
        cache_delete(&db, &info(-42), &[5]).await.unwrap();
        let mut rows = query(&db, "before", Some(-43)).await.unwrap();
        assert!(rows.next().await.unwrap().is_some());
        let mut rows = query(&db, "", Some(-42)).await.unwrap();
        assert!(rows.next().await.unwrap().is_none());
        assert_eq!(cursor(&db, 7, -42).await.unwrap(), 5);
    }
    #[tokio::test]
    async fn korean_inside_word_and_incremental_upsert() {
        let db = Builder::new_local(":memory:")
            .build()
            .await
            .unwrap()
            .connect()
            .unwrap();
        schema(&db).await.unwrap();
        assert_eq!(cursor(&db, 7, -42).await.unwrap(), 0);
        let info = Info {
            id: -42,
            name: "Sample".into(),
            own: false,
            aliases: vec![],
            username: None,
        };
        for body in ["취소", "다음주회의일정표"] {
            store(
                &db,
                &info,
                12,
                Edge {
                    first: 12,
                    exhausted: false,
                },
                &[json!({"id":12,"text":body})],
                &[],
            )
            .await
            .unwrap();
        }
        for word in ["회의일", "회의", "일", "주회의일정"] {
            let mut r = query(&db, word, None).await.unwrap();
            assert!(r.next().await.unwrap().is_some(), "{word}");
            assert!(r.next().await.unwrap().is_none());
        }
        for word in ["취소", "회의일\" OR *", "다른내용"] {
            assert!(
                query(&db, word, None)
                    .await
                    .unwrap()
                    .next()
                    .await
                    .unwrap()
                    .is_none()
            );
        }
        let mut export = query(&db, "", Some(-42)).await.unwrap();
        let row = export.next().await.unwrap().unwrap();
        let stored: Info = serde_json::from_str(row.get_str(1).unwrap()).unwrap();
        assert_eq!(stored.id, info.id);
        assert_eq!(cursor(&db, 7, -42).await.unwrap(), 12);
        assert!(cursor(&db, 8, -42).await.is_err());
    }
}
