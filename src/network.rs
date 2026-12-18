//! Shared page boundary for interactive reads, repair after gaps and snapshots.
//! A short Telegram slice is not evidence of exhaustion. Keep the server cursor.
use crate::{
    Account, Error, Result,
    cli::Request,
    peer::{Chat, Info, SERVICE},
    read::kind,
};
use grammers_client::{
    media::Media,
    peer::{Peer, User},
    tl::{enums as e, functions::messages as rpc},
};
use grammers_session::{
    Session,
    types::{PeerId, PeerRef},
};
use serde_json::{Value, json};
use std::collections::HashMap;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Offset {
    pub id: i32,
    pub peer: Option<PeerRef>,
    pub rate: i32,
}
impl Offset {
    pub fn at(id: i32) -> Self {
        Self {
            id,
            ..Self::default()
        }
    }
}

#[derive(Debug)]
pub struct Item {
    pub id: i32,
    pub date: i32,
    pub row: Option<Value>,
}
pub struct Page {
    pub items: Vec<Item>,
    pub next: Option<Offset>,
}
pub(crate) trait History {
    async fn page(&self, offset: Offset, n: usize, newer: bool) -> Result<Page>;
}

pub(crate) trait Snapshot: History {
    async fn refresh(&self, ids: &[i32]) -> Result<Vec<Option<Value>>>;
}
impl Snapshot for Telegram<'_> {
    async fn refresh(&self, ids: &[i32]) -> Result<Vec<Option<Value>>> {
        let chat = self.chat.ok_or_else(Error::usage)?;
        let messages = self.account.c.get_messages_by_id(chat.to, ids).await?;
        Ok(messages
            .into_iter()
            .map(|m| {
                m.filter(crate::read::visible)
                    .map(|m| self.account.row_in(&m, Some(chat)))
            })
            .collect())
    }
}

pub struct Telegram<'a> {
    account: &'a Account<'a>,
    chat: Option<&'a Chat>,
    query: &'a str,
    from: Option<e::InputPeer>,
    local_sender: std::cell::Cell<bool>,
    media: e::MessagesFilter,
    min_date: i32,
    max_date: i32,
}
fn filter(media: Option<&str>) -> e::MessagesFilter {
    use e::MessagesFilter::*;
    match media {
        Some("photo") => InputMessagesFilterPhotos,
        Some("video") => InputMessagesFilterVideo,
        Some("video_note") => InputMessagesFilterRoundVideo,
        Some("voice") => InputMessagesFilterVoice,
        Some("audio") => InputMessagesFilterMusic,
        Some("gif") => InputMessagesFilterGif,
        Some("document") => InputMessagesFilterDocument,
        Some("contact") => InputMessagesFilterContacts,
        Some("poll") => InputMessagesFilterPoll,
        Some("geo" | "geolive" | "venue") => InputMessagesFilterGeo,
        _ => InputMessagesFilterEmpty,
    }
}
impl<'a> Telegram<'a> {
    pub fn room(account: &'a Account<'a>, chat: &'a Chat) -> Self {
        Self {
            account,
            chat: Some(chat),
            query: "",
            from: None,
            local_sender: false.into(),
            media: filter(None),
            min_date: 0,
            max_date: 0,
        }
    }
    pub async fn search(
        account: &'a Account<'a>,
        chat: Option<&'a Chat>,
        a: &'a Request<'_>,
    ) -> Result<Self> {
        // messages.searchGlobal has no from_id. Do not guess an access hash
        // for a group member not in the grammers cache; match locally instead.
        let from = match (chat, a.from) {
            (Some(_), Some(id)) if id == account.id() => Some(e::InputPeer::PeerSelf),
            // A broadcast channel's own posts have no from_id; searching
            // by its peer is also admin-only on some servers.
            (Some(c), Some(id)) if id == c.info.id && id < 0 => None,
            (Some(c), Some(id)) if id == c.info.id => Some(c.to.into()),
            (Some(_), Some(id)) => match PeerId::from_bot_api_dialog_id(id) {
                Some(peer) => account
                    .session
                    .peer_ref(peer)
                    .await
                    .map_err(|_| Error::new("session_error", "Cannot read the peer cache."))?
                    .map(Into::into),
                None => None,
            },
            _ => None,
        };
        let seconds = |s: i64| i32::try_from(s).ok().filter(|n| *n > 0).unwrap_or_default();
        Ok(Self {
            account,
            chat,
            query: a.args.first().map_or("", String::as_str),
            from,
            local_sender: false.into(),
            media: filter(a.opt("media")),
            min_date: a.since.map_or(0, |t| seconds(t.as_second())),
            max_date: a.before.map_or(0, |t| {
                seconds(t.as_second() + i64::from(t.subsec_nanosecond() > 0))
            }),
        })
    }
    async fn request(
        &self,
        offset: Offset,
        limit: i32,
        newer: bool,
    ) -> Result<e::messages::Messages> {
        let c = &self.account.c;
        let q = self.query.to_owned();
        let filter = self.media.clone();
        let (min_date, max_date) = (self.min_date, self.max_date);
        let offset_id = offset.id;
        let Some(chat) = self.chat else {
            return Ok(c
                .invoke(&rpc::SearchGlobal {
                    q,
                    filter,
                    min_date,
                    max_date,
                    limit,
                    offset_id,
                    offset_peer: offset.peer.map_or(e::InputPeer::Empty, Into::into),
                    offset_rate: offset.rate,
                    folder_id: None,
                    community: None,
                    broadcasts_only: false,
                    groups_only: false,
                    users_only: false,
                })
                .await?);
        };
        let peer = chat.to.into();
        if !q.is_empty()
            || self.from.is_some() && !self.local_sender.get()
            || !matches!(filter, e::MessagesFilter::InputMessagesFilterEmpty)
        {
            let mut request = rpc::Search {
                peer: chat.to.into(),
                q,
                from_id: if self.local_sender.get() {
                    None
                } else {
                    self.from.clone()
                },
                filter,
                min_date,
                max_date,
                offset_id,
                limit,
                add_offset: 0,
                min_id: 0,
                max_id: 0,
                hash: 0,
                saved_peer_id: None,
                saved_reaction: None,
                top_msg_id: None,
            };
            match c.invoke(&request).await {
                Ok(results) => return Ok(results),
                Err(e)
                    if request.from_id.is_some()
                        && (e.is("CHAT_ADMIN_REQUIRED")
                            || e.is("FROM_PEER_INVALID")
                            || e.is("SEARCH_QUERY_EMPTY")) =>
                {
                    // Retry only the rejected *read*, without from_id. Never
                    // weaken the local predicate or retry a wait or I/O error.
                    self.local_sender.set(true);
                    if !request.q.is_empty()
                        || !matches!(request.filter, e::MessagesFilter::InputMessagesFilterEmpty)
                    {
                        request.from_id = None;
                        return Ok(c.invoke(&request).await?);
                    }
                }
                Err(e) => return Err(e.into()),
            }
        }
        // With a negative add_offset Telegram includes the pivot. Move it
        // one past the last emitted ID, or a one-row page can be empty.
        Ok(c.invoke(&rpc::GetHistory {
            peer,
            limit,
            offset_id: if newer {
                offset_id.saturating_add(1)
            } else {
                offset_id
            },
            offset_date: if offset_id == 0 && !newer {
                max_date
            } else {
                0
            },
            add_offset: if newer { -limit } else { 0 },
            min_id: if newer { offset_id } else { 0 },
            max_id: 0,
            hash: 0,
        })
        .await?)
    }

    // Raw search exposes arbitrary from_id and global date/rate cursors
    // unavailable on grammers' friendly iterators.
    fn decode(&self, m: e::Message, peers: &HashMap<i64, Peer>) -> Result<(Item, Option<i64>)> {
        let id = m.id();
        let (room, from, out, post, date, author, reply, media, text) = match m {
            e::Message::Empty(v) => {
                return Ok((
                    Item {
                        id,
                        date: 0,
                        row: None,
                    },
                    v.peer_id.and_then(marked),
                ));
            }
            e::Message::Service(v) => (
                v.peer_id,
                v.from_id,
                v.out,
                v.post,
                v.date,
                None,
                None,
                None,
                String::new(),
            ),
            e::Message::Message(v) => {
                let reply = match v.reply_to {
                    Some(e::MessageReplyHeader::Header(h)) => h.reply_to_msg_id,
                    _ => None,
                };
                (
                    v.peer_id,
                    v.from_id,
                    v.out,
                    v.post,
                    v.date,
                    v.post_author,
                    reply,
                    v.media,
                    v.message,
                )
            }
        };
        let room = marked(room).ok_or_else(Error::usage)?;
        let me = self.account.id();
        let sender = from.and_then(marked).or_else(|| {
            if room > 0 && out {
                Some(me)
            } else {
                (room > 0 || post).then_some(room)
            }
        });
        let policy = &self.account.cfg.policy;
        let mut item = Item {
            id,
            date,
            row: None,
        };
        if room != SERVICE
            && sender != Some(SERVICE)
            && self.chat.map_or_else(
                || {
                    !policy.restricted()
                        || peers
                            .get(&room)
                            .is_some_and(|p| policy.check(&Info::new(p), false).is_ok())
                },
                |c| room == c.info.id,
            )
        {
            let name = sender
                .and_then(|s| {
                    if s == me {
                        Some(&self.account.me)
                    } else {
                        peers.get(&s)
                    }
                })
                .map(|p| Info::new(p).name)
                .filter(|n| !n.is_empty())
                .or_else(|| {
                    self.chat
                        .filter(|c| post && sender == Some(c.info.id))
                        .map(|c| c.info.name.clone())
                })
                .or(author);
            let time = jiff::Timestamp::from_second(i64::from(date))
                .map_err(|_| Error::usage())?
                .to_string()
                .replace('Z', "+00:00");
            item.row = Some(
                json!({"id":id,"chat_id":room,"sender_id":sender,"sender_name":name,"time":time,
                "reply_to":reply,"media_type":media.and_then(Media::from_raw).map(kind),"text":text}),
            );
        }
        Ok((item, Some(room)))
    }
}
fn marked(peer: e::Peer) -> Option<i64> {
    PeerId::from(peer).bot_api_dialog_id()
}
fn stalled() -> Error {
    Error::new(
        "incomplete_history",
        "No usable continuation for this page. Narrow the search.",
    )
}

impl History for Telegram<'_> {
    async fn page(&self, offset: Offset, n: usize, newer: bool) -> Result<Page> {
        use e::messages::Messages::*;
        let (mut messages, users, chats, rate, end) = match self
            .request(
                offset,
                i32::try_from(n.min(100)).map_err(|_| Error::usage())?,
                newer,
            )
            .await?
        {
            Messages(p) => (p.messages, p.users, p.chats, 0, true),
            Slice(p) => (
                p.messages,
                p.users,
                p.chats,
                p.next_rate.unwrap_or_default(),
                false,
            ),
            ChannelMessages(p) => (p.messages, p.users, p.chats, 0, false),
            NotModified(_) => return Err(stalled()),
        };
        if newer {
            messages.reverse();
        }
        let c = &self.account.c;
        let peers = users
            .into_iter()
            .map(|u| Peer::User(User::from_raw(c, u)))
            .chain(chats.into_iter().map(|p| Peer::from_raw(c, p)))
            .map(|p| (p.id().bot_api_dialog_id_unchecked(), p))
            .collect::<HashMap<_, _>>();
        let mut items = Vec::with_capacity(messages.len());
        let mut room = None;
        for m in messages {
            let (item, r) = self.decode(m, &peers)?;
            room = r;
            items.push(item);
        }
        let mut next = None;
        if !end && let Some(last) = items.last() {
            let peer = if self.chat.is_none() {
                Some(
                    peers
                        .get(&room.ok_or_else(stalled)?)
                        .ok_or_else(stalled)?
                        .to_ref()
                        .await
                        .ok()
                        .flatten()
                        .ok_or_else(stalled)?,
                )
            } else {
                None
            };
            let cursor = Offset {
                id: last.id,
                peer,
                rate,
            };
            if cursor == offset
                || last.id <= 0
                || (self.chat.is_some() && offset.id > 0 && (last.id > offset.id) != newer)
            {
                return Err(stalled());
            }
            next = Some(cursor);
        }
        Ok(Page { items, next })
    }
}

#[cfg(test)]
pub(crate) mod fake {
    use super::*;
    use std::{cell::RefCell, collections::VecDeque};
    pub struct Fake {
        expected: RefCell<VecDeque<(i32, bool, Result<Page>)>>,
        pub refresh: Vec<Option<Value>>,
    }
    impl Fake {
        pub fn new(calls: Vec<(i32, bool, Result<Page>)>) -> Self {
            Self {
                expected: RefCell::new(calls.into()),
                refresh: vec![],
            }
        }
        pub fn done(&self) {
            assert!(self.expected.borrow().is_empty())
        }
    }
    impl History for Fake {
        async fn page(&self, offset: Offset, n: usize, newer: bool) -> Result<Page> {
            let (id, direction, result) = self
                .expected
                .borrow_mut()
                .pop_front()
                .expect("unexpected request");
            assert_eq!((id, direction), (offset.id, newer));
            if let Ok(p) = &result {
                assert!(p.items.len() <= n && n <= 100)
            }
            result
        }
    }
    impl Snapshot for Fake {
        async fn refresh(&self, ids: &[i32]) -> Result<Vec<Option<Value>>> {
            assert_eq!(ids, &[12, 11]);
            Ok(self.refresh.clone())
        }
    }
    pub fn item(id: i32) -> Item {
        Item {
            id,
            date: 1000 + id,
            row: Some(
                json!({"id":id,"chat_id":-42,"sender_id":if id==1{99}else{7},"text":format!("message{id}")}),
            ),
        }
    }
    pub fn page(ids: impl IntoIterator<Item = i32>, more: bool) -> Result<Page> {
        let items = ids.into_iter().map(item).collect::<Vec<_>>();
        let next = more.then(|| Offset::at(items.last().unwrap().id));
        Ok(Page { items, next })
    }
}
