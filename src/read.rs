use crate::{
    Account, Error, Result,
    cli::Request,
    network::{History, Offset, Telegram},
    peer::{Chat, Info, SERVICE, migrated},
};
use grammers_client::{media::Media, message::Message, tl};
use serde_json::{Value, json};

pub(crate) fn kind(media: Media) -> &'static str {
    match media {
        Media::Photo(_) => "photo",
        Media::Sticker(_) => "sticker",
        Media::Contact(_) => "contact",
        Media::Poll(_) => "poll",
        Media::Geo(_) => "geo",
        Media::GeoLive(_) => "geolive",
        Media::Venue(_) => "venue",
        Media::WebPage(_) => "web_preview",
        Media::Dice(_) => "dice",
        Media::Document(d) => {
            if let Some(tl::enums::Document::Document(raw)) = &d.raw.document {
                use tl::enums::DocumentAttribute as A;
                for attr in &raw.attributes {
                    match attr {
                        A::Audio(a) if a.voice => return "voice",
                        A::Video(v) if v.round_message => return "video_note",
                        _ => {}
                    }
                }
            }
            let mime = d.mime_type().unwrap_or_default();
            if d.is_animated() || mime == "image/gif" {
                "gif"
            } else if mime.starts_with("video/") {
                "video"
            } else if mime.starts_with("audio/") {
                "audio"
            } else {
                "document"
            }
        }
        _ => "other",
    }
}
fn date(m: &Message) -> String {
    m.date().to_string().replace('Z', "+00:00")
}
pub fn visible(m: &Message) -> bool {
    !matches!(m.raw, tl::enums::Message::Empty(_))
        && m.peer_id().bot_api_dialog_id() != Some(SERVICE)
        && m.sender_id().and_then(|id| id.bot_api_dialog_id()) != Some(SERVICE)
}
impl Account<'_> {
    pub fn row(&self, m: &Message) -> Value {
        self.row_in(m, None)
    }
    pub fn row_in(&self, m: &Message, chat: Option<&Chat>) -> Value {
        let sender_id = m
            .sender_id()
            .map(|s| s.bot_api_dialog_id().unwrap_or(self.id()))
            .or_else(|| m.post().then(|| m.peer_id().bot_api_dialog_id()).flatten());
        let sender = m
            .sender()
            .or_else(|| (sender_id == Some(self.id())).then_some(&self.me));
        let name = sender
            .map(|p| Info::new(p).name)
            .filter(|n| !n.is_empty())
            .or_else(|| {
                // Unsigned channel posts usually omit from_id. Updates can
                // omit the peer map too, so retain the exact resolved dialog.
                if !m.post() || sender_id != m.peer_id().bot_api_dialog_id() {
                    return None;
                }
                m.peer()
                    .map(|p| Info::new(p).name)
                    .or_else(|| {
                        chat.filter(|c| Some(c.info.id) == sender_id)
                            .map(|c| c.info.name.clone())
                    })
                    .filter(|s| !s.is_empty())
            })
            .or_else(|| m.post_author().map(str::to_owned));
        json!({"id":m.id(),"chat_id":m.peer_id().bot_api_dialog_id().unwrap_or(self.id()),
            "sender_id":sender_id,"sender_name":name,"time":date(m),
            "reply_to":m.reply_to_message_id(),"media_type":m.media().map(kind),"text":m.text()})
    }
    pub async fn chats(&self, a: &Request<'_>) -> Result<Value> {
        let mut rows = vec![];
        // Fetch a small first page for a short plain listing. Extend the
        // iterator budget as candidates are consumed, including hidden rows.
        let step = if a.name == "chats" && !a.flag("unread") && !self.cfg.policy.restricted() {
            (a.limit + 2).min(100)
        } else {
            100
        };
        let mut dialogs = self.c.iter_dialogs().limit(step);
        let mut inspected = 0;
        while let Some(d) = dialogs.next().await? {
            inspected += 1;
            dialogs = dialogs.limit(inspected + step);
            let tl::enums::Dialog::Dialog(ref raw) = d.raw else {
                continue;
            };
            let info = Info::new(&d.peer);
            if migrated(&d.peer)
                || self.cfg.policy.check(&info, false).is_err()
                || ((a.flag("unread") || a.name == "unread")
                    && raw.unread_count == 0
                    && !raw.unread_mark)
            {
                continue;
            }
            let mut row = json!(info);
            row["unread"] = json!(raw.unread_count);
            row["time"] = json!(d.last_message.as_ref().map(date));
            rows.push(row);
            if rows.len() == a.limit {
                break;
            }
        }
        Ok(json!({"chats":rows}))
    }
    pub async fn history(&self, a: &Request<'_>, chat: Option<&Chat>) -> Result<Value> {
        let source = Telegram::search(self, chat, a).await?;
        scan(&source, a).await
    }

    pub async fn one(&self, chat: &Chat, id: i32) -> Result<Message> {
        self.c
            .get_messages_by_id(chat.to, &[id])
            .await?
            .into_iter()
            .flatten()
            .find(|m| {
                m.id() == id && m.peer_id().bot_api_dialog_id() == Some(chat.info.id) && visible(m)
            })
            .ok_or_else(|| Error::new("reply_not_found", "That message is not in this chat."))
    }
}

async fn scan(source: &impl History, a: &Request<'_>) -> Result<Value> {
    let mut offset = Offset::default();
    let mut rows = vec![];
    let mut scanned = 0;
    let mut seen = std::collections::HashSet::new();
    let exhausted = 'pages: loop {
        let take = if a.from.is_none() && a.opt("media").is_none() && a.before.is_none() {
            a.limit - rows.len()
        } else {
            100
        };
        let page = source
            .page(offset, (a.scan_limit - scanned).min(take), false)
            .await?;
        let count = page.items.len();
        for (i, item) in page.items.into_iter().enumerate() {
            scanned += 1;
            let old = item.id <= a.after
                || (item.date != 0
                    && a.since
                        .is_some_and(|d| i64::from(item.date) <= d.as_second()));
            if old && a.peer.is_some() {
                break 'pages true;
            }
            if !old
                && let Some(row) = item.row
                && a.from.is_none_or(|id| row["sender_id"] == id)
                && a.before.is_none_or(|d| {
                    i64::from(item.date) < d.as_second()
                        || (i64::from(item.date) == d.as_second() && d.subsec_nanosecond() > 0)
                })
                && a.opt("media").is_none_or(|m| row["media_type"] == m)
                && seen.insert((row["chat_id"].as_i64(), item.id))
            {
                rows.push(row);
            }
            if rows.len() == a.limit || scanned == a.scan_limit {
                break 'pages i + 1 == count && page.next.is_none();
            }
        }
        let Some(next) = page.next else { break true };
        offset = next;
    };
    Ok(json!({"messages":rows,"scanned":scanned,"exhausted":exhausted}))
}

#[tokio::test]
async fn sparse_filter_obeys_budget_and_continues_through_short_pages() {
    use crate::network::fake::*;
    let root = crate::cli::cli()
        .try_get_matches_from(["tgram", "read", "-42", "--from", "99"])
        .unwrap();
    let mut a = Request::parse(&root, &crate::Config::default()).unwrap();
    let fake = Fake::new(vec![
        (0, false, page((3..=102).rev(), true)),
        (3, false, page([2], true)),
        (2, false, page([1], false)),
    ]);
    let v = scan(&fake, &a).await.unwrap();
    assert_eq!(v["messages"][0]["id"], 1);
    assert_eq!(v["scanned"], 102);
    assert_eq!(v["exhausted"], true);
    fake.done();
    a.scan_limit = 100;
    let fake = Fake::new(vec![(0, false, page((3..=102).rev(), true))]);
    let v = scan(&fake, &a).await.unwrap();
    assert_eq!(v, json!({"messages":[],"scanned":100,"exhausted":false}));
    fake.done();
}
