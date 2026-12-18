//! Explicitly confirmed account changes. Never send an access hash or file reference to stdout.
use crate::{
    Account, Error, Result,
    cli::Request,
    config::{self, PAUSE},
    peer::{self, Chat, Info, Policy},
};
use grammers_client::{
    session::types::{PeerId, PeerKind, PeerRef},
    tl::{enums as e, functions as f, types as t},
};
use serde_json::{Value, json};

fn refused() -> Error {
    Error::new("not_applied", "Telegram did not confirm this change.")
}
fn wrong_type() -> Error {
    Error::new(
        "wrong_peer",
        "This command requires a compatible group or channel.",
    )
}
fn id(filter: &e::DialogFilter) -> Option<i32> {
    match filter {
        e::DialogFilter::Filter(v) => Some(v.id),
        e::DialogFilter::Chatlist(v) => Some(v.id),
        _ => None,
    }
}
fn folder(id: i32, title: &str, peers: Vec<e::InputPeer>) -> t::DialogFilter {
    t::DialogFilter {
        id,
        title: t::TextWithEntities {
            text: title.into(),
            entities: vec![],
        }
        .into(),
        include_peers: peers,
        pinned_peers: vec![],
        exclude_peers: vec![],
        contacts: false,
        non_contacts: false,
        groups: false,
        broadcasts: false,
        bots: false,
        exclude_muted: false,
        exclude_read: false,
        exclude_archived: false,
        title_noanimate: false,
        emoticon: None,
        color: None,
    }
}
fn edit_members(filter: &mut t::DialogFilter, peer: PeerRef, include: bool) {
    let other = |p: &e::InputPeer| match p {
        e::InputPeer::Empty => true,
        _ => PeerRef::from(p.clone()).id != peer.id,
    };
    filter.include_peers.retain(other);
    if include {
        filter.exclude_peers.retain(other);
        filter.include_peers.push(peer.into());
    } else {
        filter.pinned_peers.retain(other);
        if filter.contacts
            || filter.non_contacts
            || filter.bots
            || filter.groups
            || filter.broadcasts
        {
            filter.exclude_peers.retain(other);
            filter.exclude_peers.push(peer.into());
        }
    }
}

struct InvitePreview {
    title: String,
    kind: &'static str,
    member_count: i64,
    approval_needed: bool,
    info: Info,
    known_identity: bool,
    already_member: bool,
}
fn chat_invite_fields(chat: &e::Chat) -> Option<(String, &'static str, i64, Info)> {
    match chat {
        e::Chat::Chat(v) => {
            let info = Info {
                id: PeerId::chat_unchecked(v.id).bot_api_dialog_id_unchecked(),
                name: v.title.clone(),
                username: None,
                aliases: vec![],
                own: false,
            };
            Some((
                v.title.clone(),
                "group",
                i64::from(v.participants_count),
                info,
            ))
        }
        e::Chat::Channel(v) => {
            let aliases = v
                .usernames
                .as_ref()
                .into_iter()
                .flatten()
                .map(|u| match u {
                    e::Username::Username(u) => u.username.clone(),
                })
                .collect::<Vec<_>>();
            let username = v.username.clone().or_else(|| aliases.first().cloned());
            let info = Info {
                id: PeerId::channel_unchecked(v.id).bot_api_dialog_id_unchecked(),
                name: v.title.clone(),
                username,
                aliases,
                own: false,
            };
            let kind = if v.megagroup { "supergroup" } else { "channel" };
            Some((
                v.title.clone(),
                kind,
                i64::from(v.participants_count.unwrap_or_default()),
                info,
            ))
        }
        e::Chat::ChannelForbidden(v) => {
            let info = Info {
                id: PeerId::channel_unchecked(v.id).bot_api_dialog_id_unchecked(),
                name: v.title.clone(),
                username: None,
                aliases: vec![],
                own: false,
            };
            let kind = if v.megagroup { "supergroup" } else { "channel" };
            Some((v.title.clone(), kind, 0, info))
        }
        e::Chat::Forbidden(v) => {
            let info = Info {
                id: PeerId::chat_unchecked(v.id).bot_api_dialog_id_unchecked(),
                name: v.title.clone(),
                username: None,
                aliases: vec![],
                own: false,
            };
            Some((v.title.clone(), "group", 0, info))
        }
        _ => None,
    }
}
fn invite_preview(result: e::ChatInvite) -> Result<InvitePreview> {
    match result {
        e::ChatInvite::Invite(v) => {
            let kind = if v.megagroup {
                "supergroup"
            } else if v.broadcast || v.channel {
                "channel"
            } else {
                "group"
            };
            let info = Info {
                id: 0,
                name: v.title.clone(),
                username: None,
                aliases: vec![],
                own: false,
            };
            Ok(InvitePreview {
                title: v.title,
                kind,
                member_count: i64::from(v.participants_count),
                approval_needed: v.request_needed,
                info,
                known_identity: false,
                already_member: false,
            })
        }
        e::ChatInvite::Already(v) => {
            let (title, kind, member_count, info) =
                chat_invite_fields(&v.chat).ok_or_else(invite_unavailable)?;
            Ok(InvitePreview {
                title,
                kind,
                member_count,
                approval_needed: false,
                info,
                known_identity: true,
                already_member: true,
            })
        }
        e::ChatInvite::Peek(v) => {
            let (title, kind, member_count, info) =
                chat_invite_fields(&v.chat).ok_or_else(invite_unavailable)?;
            Ok(InvitePreview {
                title,
                kind,
                member_count,
                approval_needed: false,
                info,
                known_identity: true,
                already_member: false,
            })
        }
    }
}
fn invite_unavailable() -> Error {
    Error::new(
        "invite_unavailable",
        "This invite does not identify a supported chat.",
    )
}
fn check_invite_policy(policy: &Policy, view: &InvitePreview) -> Result<()> {
    policy.check(&view.info, true)?;
    if !view.known_identity
        && (!policy.allow.is_empty() || !policy.block.is_empty() || !policy.block_write.is_empty())
    {
        return Err(Error::new(
            "blocked_peer",
            "This invite does not identify the chat; the block policy cannot be checked.",
        ));
    }
    Ok(())
}
fn invite_preview_json(view: &InvitePreview) -> Value {
    json!({
        "title": view.title,
        "kind": view.kind,
        "member_count": view.member_count,
        "approval_needed": view.approval_needed,
    })
}
fn exported_invite_json(value: &e::ExportedChatInvite) -> Option<Value> {
    let e::ExportedChatInvite::ChatInviteExported(v) = value else {
        return None;
    };
    Some(json!({
        "link": v.link,
        "revoked": v.revoked,
        "permanent": v.permanent,
        "approval_needed": v.request_needed,
        "date": v.date,
        "expire_date": v.expire_date,
        "usage_limit": v.usage_limit,
        "usage": v.usage,
        "title": v.title,
    }))
}
fn created_chat_id(updates: &e::Updates, channel: bool) -> Option<i64> {
    let inspect = |update: &e::Update| -> Option<i64> {
        match update {
            e::Update::Channel(v) if channel => {
                Some(PeerId::channel_unchecked(v.channel_id).bot_api_dialog_id_unchecked())
            }
            e::Update::Chat(v) if !channel => {
                Some(PeerId::chat_unchecked(v.chat_id).bot_api_dialog_id_unchecked())
            }
            e::Update::NewChannelMessage(v) if channel => match &v.message {
                e::Message::Message(m) => PeerId::from(m.peer_id.clone()).bot_api_dialog_id(),
                e::Message::Service(m) => PeerId::from(m.peer_id.clone()).bot_api_dialog_id(),
                _ => None,
            },
            e::Update::NewMessage(v) if !channel => match &v.message {
                e::Message::Message(m) => PeerId::from(m.peer_id.clone()).bot_api_dialog_id(),
                e::Message::Service(m) => PeerId::from(m.peer_id.clone()).bot_api_dialog_id(),
                _ => None,
            },
            _ => None,
        }
    };
    let (updates_list, chats): (&[e::Update], &[e::Chat]) = match updates {
        e::Updates::Updates(v) => (&v.updates, &v.chats),
        e::Updates::Combined(v) => (&v.updates, &v.chats),
        e::Updates::UpdateShort(v) => {
            return inspect(&v.update);
        }
        e::Updates::UpdateShortChatMessage(v) if !channel => {
            return Some(PeerId::chat_unchecked(v.chat_id).bot_api_dialog_id_unchecked());
        }
        _ => (&[], &[]),
    };
    for update in updates_list {
        if let Some(id) = inspect(update) {
            return Some(id);
        }
    }
    for chat in chats {
        match (channel, chat) {
            (true, e::Chat::Channel(v)) => {
                return Some(PeerId::channel_unchecked(v.id).bot_api_dialog_id_unchecked());
            }
            (true, e::Chat::ChannelForbidden(v)) => {
                return Some(PeerId::channel_unchecked(v.id).bot_api_dialog_id_unchecked());
            }
            (false, e::Chat::Chat(v)) => {
                return Some(PeerId::chat_unchecked(v.id).bot_api_dialog_id_unchecked());
            }
            (false, e::Chat::Forbidden(v)) => {
                return Some(PeerId::chat_unchecked(v.id).bot_api_dialog_id_unchecked());
            }
            _ => {}
        }
    }
    None
}
impl Account<'_> {
    pub async fn create_chat(&self, a: &Request<'_>, out: &mut Value) -> Result<Value> {
        let channel = a.name == "create-channel";
        let title = a.args.first().ok_or_else(Error::usage)?.clone();
        let about = a.opt("about").map(str::to_owned);
        let mut inputs = Vec::new();
        if !channel {
            let mut seen = std::collections::HashSet::new();
            for value in &a.users {
                let user = peer::resolve(&self.c, &self.me, value, &self.cfg.policy, true).await?;
                if user.info.own || user.to.id.kind() != PeerKind::User {
                    return Err(Error::new(
                        "wrong_peer",
                        "--user must identify another user.",
                    ));
                }
                let bare = user.to.id.bare_id().ok_or_else(Error::usage)?;
                if seen.insert(bare) {
                    inputs.push(e::InputUser::User(t::InputUser {
                        user_id: bare,
                        access_hash: user.to.auth.hash(),
                    }));
                }
            }
        }
        let marker = self.cfg.state.join("create");
        config::pace(&marker).await?;
        out["delivery"] = json!("unknown");
        let updates = if channel {
            self.c
                .invoke(&f::channels::CreateChannel {
                    broadcast: true,
                    megagroup: false,
                    for_import: false,
                    forum: false,
                    title,
                    about: about.clone().unwrap_or_default(),
                    geo_point: None,
                    address: None,
                    ttl_period: None,
                })
                .await?
        } else {
            let e::messages::InvitedUsers::Users(created) = self
                .c
                .invoke(&f::messages::CreateChat {
                    users: inputs,
                    title,
                    ttl_period: None,
                })
                .await?;
            created.updates
        };
        let id = created_chat_id(&updates, channel).ok_or_else(|| {
            Error::new(
                "unconfirmed",
                "Telegram returned no new chat ID; inspect chats before retrying.",
            )
        })?;
        let mut result = json!({"chat_id":id});
        if !channel && let Some(about) = about {
            let peer = e::InputPeer::Chat(t::InputPeerChat { chat_id: -id });
            let ok = self
                .c
                .invoke(&f::messages::EditChatAbout { peer, about })
                .await
                .unwrap_or(false);
            if !ok {
                result["about_updated"] = json!(false);
            }
        }
        out["delivery"] = json!("confirmed");
        config::defer(&marker, PAUSE)?;
        Ok(result)
    }
    pub async fn invite_join(&self, a: &Request<'_>, out: &mut Value) -> Result<Value> {
        let hash = a.invite.as_deref().ok_or_else(Error::usage)?;
        let checked = self
            .c
            .invoke(&f::messages::CheckChatInvite {
                hash: hash.to_owned(),
            })
            .await?;
        let view = invite_preview(checked)?;
        check_invite_policy(&self.cfg.policy, &view)?;
        if !a.flag("yes") {
            let mut value = invite_preview_json(&view);
            value["joined"] = json!(false);
            return Ok(value);
        }
        if view.already_member {
            out["delivery"] = json!("confirmed");
            let mut value = invite_preview_json(&view);
            value["action"] = json!("join");
            value["joined"] = json!(true);
            value["already_member"] = json!(true);
            return Ok(value);
        }
        out["delivery"] = json!("unknown");
        let result = self
            .c
            .invoke(&f::messages::ImportChatInvite {
                hash: hash.to_owned(),
            })
            .await?;
        match result {
            e::messages::ChatInviteJoinResult::Ok(_) => {
                out["delivery"] = json!("confirmed");
                Ok(json!({"action":"join","joined":true}))
            }
            e::messages::ChatInviteJoinResult::WebView(_) => Err(Error::new(
                "join_unconfirmed",
                "Telegram did not confirm the join.",
            )),
        }
    }
    pub async fn invite(&self, a: &Request<'_>, chat: &Chat, out: &mut Value) -> Result<Value> {
        if chat.to.id.kind() == PeerKind::User {
            return Err(wrong_type());
        }
        let target = chat.to;
        if a.flag("create") {
            let marker = self.cfg.state.join(chat.info.id.to_string());
            config::pace(&marker).await?;
            out["delivery"] = json!("unknown");
            let value = self
                .c
                .invoke(&f::messages::ExportChatInvite {
                    legacy_revoke_permanent: false,
                    request_needed: false,
                    peer: target.into(),
                    expire_date: None,
                    usage_limit: None,
                    title: None,
                    subscription_pricing: None,
                })
                .await?;
            let link = exported_invite_json(&value).ok_or_else(invite_unavailable)?;
            out["delivery"] = json!("confirmed");
            config::defer(&marker, PAUSE)?;
            Ok(link)
        } else {
            let e::messages::ExportedChatInvites::Invites(v) = self
                .c
                .invoke(&f::messages::GetExportedChatInvites {
                    revoked: false,
                    peer: target.into(),
                    admin_id: e::InputUser::UserSelf,
                    offset_date: None,
                    offset_link: None,
                    limit: 100,
                })
                .await?;
            let invites = v
                .invites
                .iter()
                .filter_map(exported_invite_json)
                .collect::<Vec<_>>();
            Ok(json!({"count":v.count,"invites":invites}))
        }
    }
    pub async fn folders(
        &self,
        a: &Request<'_>,
        out: &mut Value,
        chat: Option<&Chat>,
    ) -> Result<Value> {
        let e::messages::DialogFilters::Filters(list) =
            self.c.invoke(&f::messages::GetDialogFilters {}).await?;
        if a.name == "folders" {
            let rows = list
                .filters
                .iter()
                .filter_map(|filter| {
                    let (id, title, shared) = match filter {
                        e::DialogFilter::Filter(v) => (v.id, &v.title, false),
                        e::DialogFilter::Chatlist(v) => (v.id, &v.title, true),
                        _ => return None,
                    };
                    let e::TextWithEntities::Entities(title) = title;
                    Some(json!({"id":id,"name":title.text,"shared":shared}))
                })
                .collect::<Vec<_>>();
            return Ok(json!({"folders":rows}));
        }
        let (number, filter) = if a.name == "folder-create" {
            let number = (2..=255)
                .find(|n| !list.filters.iter().any(|v| id(v) == Some(*n)))
                .ok_or_else(refused)?;
            let mut peers = vec![];
            let mut ids = std::collections::HashSet::new();
            for value in &a.args[1..] {
                let peer = peer::resolve(&self.c, &self.me, value, &self.cfg.policy, true).await?;
                if ids.insert(peer.info.id) {
                    peers.push(peer.to.into())
                }
            }
            (number, Some(folder(number, &a.args[0], peers).into()))
        } else {
            let number = a.id.ok_or_else(Error::usage)?;
            let mut filter = list
                .filters
                .into_iter()
                .find_map(|v| match v {
                    e::DialogFilter::Filter(v) if v.id == number => Some(v),
                    _ => None,
                })
                .ok_or_else(|| {
                    Error::new("folder_not_found", "Select an existing non-shared folder.")
                })?;
            if a.name == "folder-delete" {
                (number, None)
            } else {
                let chat = chat.ok_or_else(Error::usage)?;
                edit_members(&mut filter, chat.to, a.name == "folder-add");
                (number, Some(filter.into()))
            }
        };
        let marker = self.cfg.state.join("folders");
        config::pace(&marker).await?;
        out["delivery"] = json!("unknown");
        if !self
            .c
            .invoke(&f::messages::UpdateDialogFilter { id: number, filter })
            .await?
        {
            return Err(refused());
        }
        out["delivery"] = json!("confirmed");
        config::defer(&marker, PAUSE)?;
        Ok(json!({"folder_id":number}))
    }

    pub async fn manage(&self, a: &Request<'_>, chat: &Chat, out: &mut Value) -> Result<Value> {
        let kind = chat.to.id.kind();
        let target = chat.to;
        let marker = self.cfg.state.join(chat.info.id.to_string());
        let mut begin = || out["delivery"] = json!("unknown");
        match a.name {
            "archive" | "unarchive" => {
                config::pace(&marker).await?;
                begin();
                self.c
                    .invoke(&f::folders::EditPeerFolders {
                        folder_peers: vec![
                            t::InputFolderPeer {
                                peer: target.into(),
                                folder_id: i32::from(a.name == "archive"),
                            }
                            .into(),
                        ],
                    })
                    .await?;
            }
            "mute" | "unmute" => {
                let until = match a.name {
                    "unmute" => 0,
                    _ if a.duration == 0 => i32::MAX,
                    _ => i32::try_from(
                        jiff::Timestamp::now().as_second()
                            + i64::try_from(a.duration).map_err(|_| Error::usage())?,
                    )
                    .map_err(|_| Error::usage())?,
                };
                config::pace(&marker).await?;
                begin();
                if !self
                    .c
                    .invoke(&f::account::UpdateNotifySettings {
                        peer: t::InputNotifyPeer {
                            peer: target.into(),
                        }
                        .into(),
                        settings: t::InputPeerNotifySettings {
                            mute_until: Some(until),
                            show_previews: None,
                            silent: None,
                            sound: None,
                            stories_muted: None,
                            stories_hide_sender: None,
                            stories_sound: None,
                        }
                        .into(),
                    })
                    .await?
                {
                    return Err(refused());
                }
            }
            "join" | "leave" => {
                if kind == PeerKind::User || (a.name == "join" && kind != PeerKind::Channel) {
                    return Err(wrong_type());
                }
                config::pace(&marker).await?;
                begin();
                if a.name == "join" {
                    self.c.join_chat(target).await?;
                } else if kind == PeerKind::Channel {
                    self.c
                        .invoke(&f::channels::LeaveChannel {
                            channel: target.into(),
                        })
                        .await?;
                } else {
                    self.c
                        .invoke(&f::messages::DeleteChatUser {
                            chat_id: target.id.bare_id_unchecked(),
                            user_id: e::InputUser::UserSelf,
                            revoke_history: false,
                        })
                        .await?;
                }
            }
            "delete-chat" => {
                if kind == PeerKind::User {
                    return Err(wrong_type());
                }
                config::pace(&marker).await?;
                begin();
                if kind == PeerKind::Channel {
                    self.c
                        .invoke(&f::channels::DeleteChannel {
                            channel: target.into(),
                        })
                        .await?;
                } else {
                    self.c
                        .invoke(&f::messages::DeleteChat {
                            chat_id: target.id.bare_id_unchecked(),
                        })
                        .await?;
                }
            }
            "ban" | "unban" | "kick" | "promote" | "demote" => {
                if kind == PeerKind::User || (kind != PeerKind::Channel && a.name != "kick") {
                    return Err(wrong_type());
                }
                let member =
                    peer::resolve(&self.c, &self.me, &a.args[0], &self.cfg.policy, true).await?;
                if member.info.own || member.to.id.kind() != PeerKind::User {
                    return Err(wrong_type());
                }
                config::pace(&marker).await?;
                begin();
                match a.name {
                    "kick" => self.c.kick_participant(target, member.to).await?,
                    "ban" | "unban" => {
                        self.c
                            .set_banned_rights(target, member.to)
                            .view_messages(a.name == "unban")
                            .await?
                    }
                    _ => {
                        let grant = a.name == "promote";
                        self.c
                            .set_admin_rights(target, member.to)
                            .delete_messages(grant)
                            .pin_messages(grant)
                            .await?
                    }
                }
                out["member_id"] = json!(member.info.id);
            }
            _ => return Err(Error::usage()),
        }
        out["delivery"] = json!("confirmed");
        config::defer(&marker, PAUSE)?;
        Ok(json!({"action":a.name}))
    }

    async fn pack(&self, name: &str) -> Result<Vec<e::Document>> {
        let set = self
            .c
            .invoke(&f::messages::GetStickerSet {
                stickerset: t::InputStickerSetShortName {
                    short_name: name.into(),
                }
                .into(),
                hash: 0,
            })
            .await?;
        match set {
            e::messages::StickerSet::Set(v) => Ok(v.documents),
            _ => Err(refused()),
        }
    }
    pub async fn stickers(&self, a: &Request<'_>) -> Result<Value> {
        let docs = if let Some(name) = a.opt("pack") {
            self.pack(name).await?
        } else if let Some(emoji) = a.opt("emoji") {
            let e::messages::Stickers::Stickers(v) = self
                .c
                .invoke(&f::messages::GetStickers {
                    emoticon: emoji.into(),
                    hash: 0,
                })
                .await?
            else {
                return Err(refused());
            };
            v.stickers
        } else {
            let e::messages::AllStickers::Stickers(v) = self
                .c
                .invoke(&f::messages::GetAllStickers { hash: 0 })
                .await?
            else {
                return Err(refused());
            };
            let packs=v.sets.into_iter().take(a.limit).map(|e::StickerSet::Set(s)|json!({"name":s.short_name,"title":s.title,"count":s.count})).collect::<Vec<_>>();
            return Ok(json!({"packs":packs}));
        };
        let stickers = docs
            .into_iter()
            .filter_map(|d| {
                let e::Document::Document(d) = d else {
                    return None;
                };
                let (emoji, set) = sticker_meta(&d)?;
                Some(json!({"id":d.id.to_string(),"emoji":emoji,"set_id":set}))
            })
            .take(a.limit)
            .collect::<Vec<_>>();
        Ok(json!({"stickers":stickers}))
    }
    pub async fn sticker(&self, args: &[String]) -> Result<t::InputMediaDocument> {
        self.pack(&args[0])
            .await?
            .into_iter()
            .find_map(|doc| match doc {
                e::Document::Document(d)
                    if d.id.to_string() == args[1] && sticker_meta(&d).is_some() =>
                {
                    Some(t::InputMediaDocument {
                        spoiler: false,
                        id: t::InputDocument {
                            id: d.id,
                            access_hash: d.access_hash,
                            file_reference: d.file_reference,
                        }
                        .into(),
                        video_cover: None,
                        video_timestamp: None,
                        ttl_seconds: None,
                        query: None,
                    })
                }
                _ => None,
            })
            .ok_or_else(|| {
                Error::new(
                    "sticker_not_found",
                    "Check the exact sticker pack and document ID.",
                )
            })
    }
}
fn sticker_meta(d: &t::Document) -> Option<(&str, Option<String>)> {
    d.attributes.iter().find_map(|attr| match attr {
        e::DocumentAttribute::Sticker(v) if !v.mask => Some((
            v.alt.as_str(),
            match &v.stickerset {
                e::InputStickerSet::Id(s) => Some(s.id.to_string()),
                _ => None,
            },
        )),
        _ => None,
    })
}

#[test]
fn folder_edits_are_local_to_the_selected_peer() {
    use grammers_session::types::PeerId;
    let peer = PeerId::user(12).unwrap().to_ambient_ref();
    let other = PeerId::user(34).unwrap().to_ambient_ref();
    let mut f = folder(2, "Examples", vec![other.into()]);
    f.exclude_peers.push(peer.into());
    edit_members(&mut f, peer, true);
    edit_members(&mut f, peer, true);
    assert_eq!(f.include_peers.len(), 2);
    assert!(f.exclude_peers.is_empty());
    f.pinned_peers.push(peer.into());
    edit_members(&mut f, peer, false);
    assert!(f.pinned_peers.is_empty());
    assert_eq!(PeerRef::from(f.include_peers[0].clone()).id, other.id);
}

#[test]
fn invite_preview_maps_fields_and_enforces_policy() {
    let invite = e::ChatInvite::Invite(t::ChatInvite {
        channel: false,
        broadcast: false,
        public: false,
        megagroup: true,
        request_needed: true,
        verified: false,
        scam: false,
        fake: false,
        can_refulfill_subscription: false,
        title: "Example Group".into(),
        about: Some("About".into()),
        photo: e::Photo::Empty(t::PhotoEmpty { id: 0 }),
        participants_count: 42,
        participants: None,
        color: 0,
        subscription_pricing: None,
        subscription_form_id: None,
        bot_verification: None,
    });
    let view = invite_preview(invite).unwrap();
    assert_eq!(view.title, "Example Group");
    assert_eq!(view.kind, "supergroup");
    assert_eq!(view.member_count, 42);
    assert!(view.approval_needed);
    assert!(!view.known_identity);
    assert_eq!(invite_preview_json(&view)["approval_needed"], true);
    check_invite_policy(&Policy::default(), &view).unwrap();
    let mut blocked = Policy::default();
    blocked.block.push("Example Group".into());
    assert_eq!(
        check_invite_policy(&blocked, &view).unwrap_err().0["code"],
        "blocked_peer"
    );
    let mut restricted = Policy::default();
    restricted.block.push("-42".into());
    assert_eq!(
        check_invite_policy(&restricted, &view).unwrap_err().0["code"],
        "blocked_peer"
    );

    let already = e::ChatInvite::Already(t::ChatInviteAlready {
        chat: e::Chat::Forbidden(t::ChatForbidden {
            id: 7,
            title: "Known Group".into(),
        }),
    });
    let known = invite_preview(already).unwrap();
    assert!(known.known_identity);
    assert!(known.already_member);
    assert_eq!(known.info.id, -7);
    assert_eq!(known.kind, "group");
    let mut by_id = Policy::default();
    by_id.block.push("-7".into());
    assert_eq!(
        check_invite_policy(&by_id, &known).unwrap_err().0["code"],
        "blocked_peer"
    );
}
#[test]
fn exported_invite_maps_link_and_approval() {
    let value = e::ExportedChatInvite::ChatInviteExported(t::ChatInviteExported {
        revoked: false,
        permanent: true,
        request_needed: true,
        link: "https://t.me/+ExampleLink".into(),
        admin_id: 7,
        date: 100,
        start_date: None,
        expire_date: None,
        usage_limit: Some(5),
        usage: Some(1),
        requested: None,
        subscription_expired: None,
        title: None,
        subscription_pricing: None,
    });
    let row = exported_invite_json(&value).unwrap();
    assert_eq!(row["link"], "https://t.me/+ExampleLink");
    assert_eq!(row["approval_needed"], true);
    assert_eq!(row["usage_limit"], 5);
}

#[test]
fn created_chat_id_reads_group_and_channel_updates() {
    let group = e::Updates::Updates(t::Updates {
        updates: vec![e::Update::Chat(t::UpdateChat { chat_id: 42 })],
        users: vec![],
        chats: vec![],
        date: 1,
        seq: 1,
    });
    assert_eq!(created_chat_id(&group, false), Some(-42));
    assert_eq!(created_chat_id(&group, true), None);
    let channel = e::Updates::UpdateShort(t::UpdateShort {
        update: e::Update::Channel(t::UpdateChannel { channel_id: 43 }),
        date: 1,
    });
    assert_eq!(
        created_chat_id(&channel, true),
        Some(PeerId::channel_unchecked(43).bot_api_dialog_id_unchecked())
    );
    assert_eq!(created_chat_id(&channel, false), None);
    assert_eq!(created_chat_id(&e::Updates::TooLong, true), None);
}
