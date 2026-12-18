use crate::{
    Account, Error, Result,
    cli::Request,
    config::private,
    network::{History, Offset, Telegram},
    peer::{Chat, Info},
    read::visible,
};
use grammers_client::{
    media::Media,
    peer::{Peer, User},
    session::types::PeerId,
    tl::{enums as e, functions as f},
};
use serde_json::{Value, json};
use std::{
    fs,
    io::{Seek, SeekFrom, Write},
    path::Path,
};

pub fn unpack(r: e::messages::Messages) -> (Vec<e::Message>, Vec<e::Chat>) {
    use e::messages::Messages::*;
    match r {
        Messages(v) => (v.messages, v.chats),
        Slice(v) => (v.messages, v.chats),
        ChannelMessages(v) => (v.messages, v.chats),
        NotModified(_) => (vec![], vec![]),
    }
}

impl Account<'_> {
    pub async fn people(&self, a: &Request<'_>, chat: Option<&Chat>) -> Result<Value> {
        let mut rows = vec![];
        let mut add = |u: User| {
            let info = Info::new(&Peer::User(u));
            if self.cfg.policy.check(&info, false).is_ok() {
                rows.push(info);
            }
            rows.len() >= a.limit
        };
        if let Some(group) = chat {
            let mut it = self.c.iter_participants(group.to);
            while let Some(p) = it.next().await? {
                if add(p.user) {
                    break;
                }
            }
        } else if let e::contacts::Contacts::Contacts(list) =
            self.c.invoke(&f::contacts::GetContacts { hash: 0 }).await?
        {
            for u in list.users {
                if add(User::from_raw(&self.c, u)) {
                    break;
                }
            }
        }
        Ok(json!({(a.name):rows}))
    }
    pub async fn message(&self, a: &Request<'_>, chat: &Chat) -> Result<Value> {
        let id = a.id.ok_or_else(Error::usage)?;
        let target = self.one(chat, id).await?;
        let mut messages = vec![self.row_in(&target, Some(chat))];
        if a.context > 0 {
            let source = Telegram::room(self, chat);
            for newer in [true, false] {
                let page = source.page(Offset::at(id), a.context, newer).await?;
                messages.extend(
                    page.items
                        .into_iter()
                        .filter(|m| m.id != id)
                        .filter_map(|m| m.row),
                );
            }
            messages.sort_by_key(|r| std::cmp::Reverse(r["id"].as_i64()));
        }
        Ok(json!({"target":id,"messages":messages}))
    }
    pub async fn discussion(&self, a: &Request<'_>, chat: &Chat) -> Result<Value> {
        let limit = i32::try_from(a.limit).map_err(|_| Error::usage())?;
        if a.name == "topics" {
            let e::messages::ForumTopics::Topics(t) = self
                .c
                .invoke(&f::messages::GetForumTopics {
                    peer: chat.to.into(),
                    q: None,
                    offset_date: 0,
                    offset_id: 0,
                    offset_topic: 0,
                    limit,
                })
                .await?;
            let rows = t
                .topics
                .into_iter()
                .filter_map(|v| match v {
                    e::ForumTopic::Topic(t) => {
                        Some(json!({"id":t.id,"title":t.title,"unread":t.unread_count,
                    "closed":t.closed,"pinned":t.pinned,"top_message":t.top_message}))
                    }
                    _ => None,
                })
                .collect::<Vec<_>>();
            return Ok(json!({"topics":rows}));
        }
        let msg_id = a.id.ok_or_else(Error::usage)?;
        self.one(chat, msg_id).await?;
        let (raw, chats) = unpack(
            self.c
                .invoke(&f::messages::GetReplies {
                    peer: chat.to.into(),
                    msg_id,
                    offset_id: 0,
                    offset_date: 0,
                    add_offset: 0,
                    limit,
                    max_id: 0,
                    min_id: 0,
                    hash: 0,
                })
                .await?,
        );
        // Channel replies live in a different peer. Check that peer before obtaining
        // full rows, never look up a channel's message IDs in the original channel.
        let mut target = chat.to;
        let mut ids = vec![];
        for raw in raw {
            let e::Message::Message(m) = raw else {
                continue;
            };
            let peer = PeerId::from(m.peer_id);
            if peer != target.id {
                if !ids.is_empty() {
                    return Err(Error::new(
                        "wrong_peer",
                        "Replies came from different chats.",
                    ));
                }
                let group = chats
                    .iter()
                    .cloned()
                    .map(|p| Peer::from_raw(&self.c, p))
                    .find(|p| p.id() == peer)
                    .ok_or_else(|| Error::new("peer_not_found", "Discussion group unavailable."))?;
                self.cfg.policy.check(&Info::new(&group), false)?;
                target =
                    group.to_ref().await.ok().flatten().ok_or_else(|| {
                        Error::new("peer_not_found", "Discussion group unavailable.")
                    })?;
            }
            ids.push(m.id);
        }
        let mut rows = vec![];
        if !ids.is_empty() {
            for m in self
                .c
                .get_messages_by_id(target, &ids)
                .await?
                .into_iter()
                .flatten()
                .filter(visible)
            {
                rows.push(self.row(&m));
            }
        }
        Ok(json!({"messages":rows,"root":msg_id}))
    }
    pub async fn download(&self, a: &Request<'_>, chat: &Chat) -> Result<Value> {
        let missing = || Error::new("no_media", "This message has no downloadable attachment.");
        let msg = self.one(chat, a.id.ok_or_else(Error::usage)?).await?;
        let media = msg.media().ok_or_else(missing)?;
        let token = match &media {
            Media::Photo(p) => p.id(),
            Media::Document(d) => d.id(),
            Media::Sticker(s) => s.document.id(),
            _ => return Err(missing()),
        };
        let dest = Path::new(&a.args[1]);
        if dest.try_exists()? {
            return Err(Error::new("exists", "Choose a new destination."));
        }
        let tmp = dest.with_added_extension(format!("{token}.part"));
        let mut file = private(&tmp, true)?;
        file.try_lock()
            .map_err(|_| Error::new("busy", "Another download is in progress."))?;
        let expected = media.size().and_then(|s| u64::try_from(s).ok());
        const CHUNK: u64 = 512 * 1024;
        let offset = file.metadata()?.len() / CHUNK * CHUNK;
        let chunks = i32::try_from(offset / CHUNK).map_err(|_| missing())?;
        let mut data = self
            .c
            .iter_download(&media)
            .chunk_size(524_288)
            .skip_chunks(chunks);
        file.seek(SeekFrom::Start(offset))?;
        let mut total = offset;
        while let Some(blob) = data.next().await? {
            file.write_all(&blob)?;
            total = file.stream_position()?;
        }
        if total == 0 || expected.is_some_and(|n| n != total) || file.metadata()?.len() != total {
            return Err(Error::new(
                "incomplete",
                "File size mismatch. Partial download retained.",
            ));
        }
        file.sync_all()?;
        fs::hard_link(&tmp, dest)?;
        drop(file);
        fs::remove_file(tmp)?;
        Ok(json!({"bytes":total,"resumed_at":offset,"path":dest}))
    }
}
