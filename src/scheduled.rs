//! Telegram reuses ordinary message numbers in an independent, per-chat queue.
use crate::{
    Account, Error, Result,
    cli::Request,
    config,
    peer::{Chat, SERVICE},
    read,
};
use grammers_client::{
    media::Media,
    message::InputMessage,
    session::types::PeerId,
    tl::{enums as e, functions::messages as rpc},
};
use serde_json::{Value, json};
use std::time::{Duration, SystemTime};

pub fn wrong_series() -> Error {
    Error::new(
        "scheduled_id",
        "This ID belongs to the schedule queue. Check scheduled and use cancel, not delete.",
    )
}

pub fn mark(row: &mut Value, at: &Value) {
    row["scheduled"] = json!(true);
    row["scheduled_id"] = json!(format!(
        "scheduled:{}",
        row["id"]
            .as_str()
            .map(str::to_owned)
            .unwrap_or_else(|| row["id"].to_string())
    ));
    row["scheduled_at"] = at.clone();
}

pub fn guard_delete(queue: &[Value], id: i32) -> Result<()> {
    if queue.iter().any(|m| m["id"] == id) {
        return Err(wrong_series());
    }
    Ok(())
}

// Telegram can deliver immediately instead of scheduling a time less than ten
// seconds away. Check again after pacing and uploading, before dispatch.
pub fn check_time(at: Option<SystemTime>) -> Result<()> {
    if at.is_some_and(|t| t <= SystemTime::now() + Duration::from_secs(10)) {
        return Err(Error::new(
            "schedule_too_soon",
            "Choose a delivery time more than ten seconds in the future.",
        ));
    }
    Ok(())
}

fn confirms_cancel(updates: e::Updates, room: i64, id: i32) -> bool {
    let updates = match updates {
        e::Updates::Updates(v) => v.updates,
        e::Updates::Combined(v) => v.updates,
        e::Updates::UpdateShort(v) => vec![v.update],
        _ => return false,
    };
    updates.into_iter().any(|u| {
        matches!(u,e::Update::DeleteScheduledMessages(ref d)
        if PeerId::from(d.peer.clone()).bot_api_dialog_id()==Some(room)
        && d.messages.contains(&id) && d.sent_messages.as_ref().is_none_or(Vec::is_empty))
    })
}

impl Account<'_> {
    pub async fn queued(&self, chat: &Chat, ids: Option<&[i32]>) -> Result<Vec<Value>> {
        let peer = chat.to.into();
        let result = match ids {
            Some(ids) => {
                self.c
                    .invoke(&rpc::GetScheduledMessages {
                        peer,
                        id: ids.to_vec(),
                    })
                    .await?
            }
            None => {
                self.c
                    .invoke(&rpc::GetScheduledHistory { peer, hash: 0 })
                    .await?
            }
        };
        let bad = || {
            Error::new(
                "unconfirmed",
                "Cannot verify the complete schedule queue. Check scheduled before acting.",
            )
        };
        if matches!(result, e::messages::Messages::NotModified(_)) {
            return Err(bad());
        }
        if let e::messages::Messages::Slice(s) = &result
            && usize::try_from(s.count).ok() != Some(s.messages.len())
        {
            return Err(bad());
        }
        let mut rows = Vec::new();
        for msg in crate::browse::unpack(result).0 {
            let e::Message::Message(m) = msg else {
                return Err(bad());
            };
            if PeerId::from(m.peer_id).bot_api_dialog_id() != Some(chat.info.id)
                || m.from_id.and_then(|p| PeerId::from(p).bot_api_dialog_id()) == Some(SERVICE)
                || m.id <= 0
            {
                return Err(bad());
            }
            let time = json!(
                jiff::Timestamp::from_second(i64::from(m.date))
                    .map_err(|_| bad())?
                    .to_string()
            );
            let reply = match m.reply_to {
                Some(e::MessageReplyHeader::Header(h)) => h.reply_to_msg_id,
                _ => None,
            };
            let mut row = json!({"id":m.id,"chat_id":chat.info.id,"time":time,"text":m.message,"reply_to":reply,
                "media_type":m.media.and_then(Media::from_raw).map(read::kind)});
            mark(&mut row, &time);
            rows.push(row);
        }
        Ok(rows)
    }

    pub async fn queue_command(
        &self,
        a: &Request<'_>,
        chat: &Chat,
        out: &mut Value,
    ) -> Result<Value> {
        let mut rows = self.queued(chat, None).await?;
        if a.name == "scheduled" {
            rows.sort_by(|l, r| l["time"].as_str().cmp(&r["time"].as_str()));
            let count = rows.len();
            rows.truncate(a.limit);
            return Ok(json!({"messages":rows,"total":count,"has_more":count>a.limit}));
        }
        let id = a.id.ok_or_else(Error::usage)?;
        let Some(before) = rows.iter().find(|row| row["id"] == id) else {
            return Err(Error::new(
                "scheduled_not_found",
                "This ID is not in this chat's queue. It may already have been sent.",
            ));
        };
        let marker = self.cfg.state.join(chat.info.id.to_string());
        config::pace(&marker).await?;
        check_time(a.schedule)?;
        out["delivery"] = json!("unknown");
        let accepted = if let Some(at) = a.schedule {
            // Supply only the date, never reconstructed text, entities or attachments.
            self.c
                .edit_message(chat.to, id, InputMessage::new().schedule_date(Some(at)))
                .await?;
            true
        } else {
            let updates = self
                .c
                .invoke(&rpc::DeleteScheduledMessages {
                    peer: chat.to.into(),
                    id: vec![id],
                })
                .await?;
            confirms_cancel(updates, chat.info.id, id)
        };
        out["delivery"] = json!("sent_unverified");
        config::defer(&marker, config::PAUSE)?;
        let after = self.queued(chat, None).await?;
        let actual = after.iter().find(|m| m["id"] == id);
        let result = match (a.schedule, actual) {
            (Some(_), Some(row))
                if row["time"] == out["scheduled_at"]
                    && row["text"] == before["text"]
                    && row["media_type"] == before["media_type"]
                    && row["reply_to"] == before["reply_to"] =>
            {
                json!({"rescheduled":true,"message":row})
            }
            (None, None) if accepted => json!({"cancelled":true}),
            _ => {
                return Err(Error::new(
                    "readback_mismatch",
                    "Check the queue and chat. Do not repeat an uncertain change.",
                ));
            }
        };
        out["delivery"] = json!("confirmed");
        Ok(result)
    }
}

#[test]
fn queue_numbers_are_not_delivered_message_ids() {
    let mut row = json!({"id":7});
    mark(&mut row, &json!("2030-01-01T00:00:00Z"));
    assert_eq!(row["scheduled_id"], "scheduled:7");
    assert_eq!(
        guard_delete(std::slice::from_ref(&row), 7).unwrap_err().0["code"],
        "scheduled_id"
    );
    guard_delete(&[row], 8).unwrap();
    assert!(check_time(Some(SystemTime::now())).is_err());
}
