use crate::{Error, Result};
use grammers_client::{Client, peer::Peer, session::types::PeerRef, tl};
use serde::Serialize;
use serde_json::json;
use std::collections::BTreeMap;

pub const SERVICE: i64 = 777000;
pub(crate) const CHANNEL: i64 = 1_000_000_000_000;

pub fn normalize(s: &str) -> &str {
    let s = s.trim();
    s.strip_prefix("id:")
        .filter(|n| {
            let digits = n.strip_prefix('-').unwrap_or(n);
            !digits.is_empty() && digits.bytes().all(|x| x.is_ascii_digit())
        })
        .unwrap_or(s)
}
fn number(s: &str) -> Option<i64> {
    if s.starts_with('+') {
        None
    } else {
        s.parse().ok()
    }
}
fn key(s: &str) -> &str {
    normalize(s).trim_start_matches('@')
}
fn blocked_alias(a: &str, b: &str) -> bool {
    let (a, b) = (key(a), key(b));
    if let (Some(x), Some(y)) = (number(a), number(b)) {
        let bare = |n: i64| {
            if n < -CHANNEL {
                n.abs_diff(-CHANNEL)
            } else {
                n.unsigned_abs()
            }
        };
        bare(x) == bare(y)
    } else {
        a.eq_ignore_ascii_case(b)
    }
}
fn denied() -> Error {
    Error::new(
        "blocked_peer",
        "This peer is outside the configured policy.",
    )
}
#[derive(Default)]
pub struct Policy {
    pub block: Vec<String>,
    pub block_write: Vec<String>,
    pub allow: Vec<String>,
}
impl Policy {
    pub fn precheck(&self, s: &str, write: bool) -> Result<()> {
        if self
            .block
            .iter()
            .chain(self.block_write.iter().filter(|_| write))
            .any(|t| blocked_alias(s, t))
        {
            Err(denied())
        } else {
            Ok(())
        }
    }
    pub fn check(&self, info: &Info, write: bool) -> Result<()> {
        if info.id == SERVICE {
            return Err(Error::new(
                "service_chat",
                "Account login messages are unavailable.",
            ));
        }
        self.precheck(&info.id.to_string(), write)?;
        self.precheck(&info.name, write)?;
        if info.own {
            self.precheck("me", write)?;
        }
        for alias in info.handles() {
            self.precheck(alias, write)?;
        }
        if !self.allow.is_empty()
            && !self.allow.iter().any(|x| {
                let x = normalize(x);
                (x == "me" && info.own)
                    || number(x) == Some(info.id)
                    || (x.starts_with('@')
                        && info.handles().any(|s| s.eq_ignore_ascii_case(key(x))))
            })
        {
            return Err(denied());
        }
        Ok(())
    }
    pub fn restricted(&self) -> bool {
        !self.allow.is_empty() || !self.block.is_empty()
    }
}
#[derive(Clone, Serialize, serde::Deserialize, Debug)]
pub struct Info {
    pub id: i64,
    pub name: String,
    pub username: Option<String>,
    #[serde(skip_serializing)]
    pub aliases: Vec<String>,
    #[serde(skip_serializing)]
    pub own: bool,
}
impl Info {
    pub fn new(p: &Peer) -> Self {
        Self {
            id: p.id().bot_api_dialog_id_unchecked(),
            name: match p {
                Peer::User(u) => u.full_name().trim().to_owned(),
                _ => p.name().unwrap_or_default().to_owned(),
            },
            username: p.username().map(str::to_owned),
            aliases: p.usernames().into_iter().map(str::to_owned).collect(),
            own: matches!(p,Peer::User(u) if u.is_self()),
        }
    }
    fn handles(&self) -> impl Iterator<Item = &str> {
        self.username
            .iter()
            .chain(&self.aliases)
            .map(String::as_str)
    }
    fn matches(&self, value: &str) -> bool {
        match number(value) {
            Some(n) => n == self.id || (self.id < -CHANNEL && self.id + CHANNEL == n),
            None => self.name == value,
        }
    }
}
pub fn migrated(p: &Peer) -> bool {
    matches!(p,Peer::Group(g) if matches!(&g.raw,tl::enums::Chat::Chat(c) if c.migrated_to.is_some()))
}
pub struct Chat {
    pub info: Info,
    pub to: PeerRef,
}
fn unique<T>(mut candidates: BTreeMap<i64, T>) -> Result<T> {
    if candidates.len() == 1 {
        return Ok(candidates.pop_first().unwrap().1);
    }
    let mut e = Error::new(
        if candidates.is_empty() {
            "peer_not_found"
        } else {
            "ambiguous_peer"
        },
        "Choose one exact dialog from tgram chats or use its @username.",
    );
    e.0["candidates"] = json!(candidates.keys().collect::<Vec<_>>());
    Err(e)
}
pub async fn resolve(
    client: &Client,
    me: &Peer,
    s: &str,
    policy: &Policy,
    write: bool,
) -> Result<Chat> {
    let s = normalize(s);
    policy.precheck(s, write)?;
    let peer = if s == "me" || number(s) == me.id().bot_api_dialog_id() {
        me.clone()
    } else if let Some(u) = s.strip_prefix('@') {
        if !(4..=32).contains(&u.len())
            || !u.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_')
        {
            return Err(Error::new(
                "invalid_username",
                "Supply one Telegram @username.",
            ));
        }
        client
            .resolve_username(u)
            .await?
            .ok_or_else(|| Error::new("peer_not_found", "Unknown username."))?
    } else {
        let mut matches = BTreeMap::new();
        let mut it = client.iter_dialogs();
        while let Some(d) = it.next().await? {
            if migrated(&d.peer) {
                continue;
            }
            let info = Info::new(&d.peer);
            if info.matches(s) {
                matches.insert(info.id, d.peer);
                // Fully marked channels and users have no Web K alias.
                // Titles and short negative IDs still need ambiguity checks.
                if number(s).is_some_and(|n| !(-CHANNEL..=0).contains(&n)) {
                    break;
                }
            }
        }
        unique(matches)?
    };
    let info = Info::new(&peer);
    policy.check(&info, write)?;
    let to = peer
        .to_ref()
        .await
        .ok()
        .flatten()
        .ok_or_else(|| Error::new("peer_not_found", "Cannot address this peer."))?;
    Ok(Chat { info, to })
}

#[cfg(test)]
mod tests {
    use super::*;
    fn room(id: i64) -> Info {
        Info {
            id,
            name: "Example".into(),
            username: Some("alpha".into()),
            aliases: vec!["spare".into()],
            own: false,
        }
    }
    #[test]
    fn ambiguous_web_and_title() {
        for s in ["-42", "Example"] {
            let hits = [room(-42), room(-CHANNEL - 42)]
                .into_iter()
                .filter(|p| p.matches(s))
                .map(|p| (p.id, p))
                .collect();
            assert_eq!(unique(hits).unwrap_err().0["code"], "ambiguous_peer");
        }
        assert!(room(-CHANNEL - 42).matches(normalize(" id:-1000000000042 ")));
        assert!(!room(-CHANNEL - 42).matches("42"));
    }
    #[test]
    fn block_all_aliases() {
        for alias in [
            "@Alpha",
            "SPARE",
            "Example",
            "-42",
            "42",
            "id:-1000000000042",
            "@-42",
        ] {
            let p = Policy {
                block_write: vec![alias.into()],
                ..Default::default()
            };
            let info = room(-CHANNEL - 42);
            assert!(p.check(&info, true).is_err(), "{alias}");
            assert!(p.check(&info, false).is_ok());
        }
        let p = Policy {
            allow: vec!["-42".into()],
            ..Default::default()
        };
        assert!(p.check(&room(-CHANNEL - 42), true).is_err());
        assert!(p.check(&room(-42), true).is_ok());
    }
}
