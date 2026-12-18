use crate::{
    Account, Error, Result,
    cli::Request,
    config::{self, Config, PAUSE},
    peer::{Chat, Info},
    read::visible,
};
use grammers_client::{
    media::{Attribute, InputMedia},
    message::{InputMessage, InputReactions},
    tl,
};
use std::time::Duration;
fn input(a: &Request<'_>, text: &str) -> InputMessage {
    let base = InputMessage::new()
        .link_preview(false)
        .silent(a.flag("silent"))
        .schedule_date(a.schedule);
    if a.flag("markdown") {
        base.markdown(text)
    } else {
        base.text(text)
    }
}
fn poll(parts: &[String]) -> tl::types::InputMediaPoll {
    let plain = |s: &str| {
        tl::types::TextWithEntities {
            text: s.into(),
            entities: vec![],
        }
        .into()
    };
    let answers = parts[1..]
        .iter()
        .enumerate()
        .map(|(n, s)| {
            tl::types::PollAnswer {
                text: plain(s),
                option: n.to_string().into_bytes(),
                media: None,
                added_by: None,
                date: None,
            }
            .into()
        })
        .collect();
    tl::types::InputMediaPoll {
        poll: tl::types::Poll {
            id: 0,
            closed: false,
            public_voters: false,
            multiple_choice: false,
            quiz: false,
            open_answers: false,
            revoting_disabled: false,
            shuffle_answers: false,
            hide_results_until_close: false,
            creator: false,
            subscribers_only: false,
            question: plain(&parts[0]),
            answers,
            close_period: None,
            close_date: None,
            countries_iso2: None,
            hash: 0,
        }
        .into(),
        correct_answers: None,
        attached_media: None,
        solution: None,
        solution_entities: None,
        solution_media: None,
    }
}
use serde_json::{Value, json};

fn record(out: &mut Value, mut row: Value, kind: &str, id: i64) -> Result<()> {
    if row["id"].as_i64().is_none_or(|i| i <= 0) || row["chat_id"] != id {
        return Err(Error::new(
            "unconfirmed",
            "Inspect the chat before any retry.",
        ));
    }
    row["kind"] = json!(kind);
    if out["scheduled"] == true {
        crate::scheduled::mark(&mut row, &out["scheduled_at"]);
    }
    out["sent"].as_array_mut().unwrap().push(row);
    out["delivery"] = json!("confirmed");
    Ok(())
}

fn verify(out: &mut Value, rows: &[Value], reply: Option<i32>) -> Result<Value> {
    let sent = out["sent"].as_array().unwrap();
    let text = |v: &Value| v["text"].as_str().unwrap_or_default().trim().to_owned();
    if rows.len() != sent.len()
        || sent.iter().zip(rows).any(|(item, read)| {
            read["id"] != item["id"]
                || read["chat_id"] != item["chat_id"]
                || text(item) != text(read)
                || (item["scheduled"] == true && item["scheduled_at"] != read["time"])
                || (item["kind"] == "file" && read["media_type"].is_null())
                || (item["kind"] == "sticker" && read["media_type"] != "sticker")
                || reply.is_some_and(|id| read["reply_to"] != id)
        })
    {
        return Err(Error::new(
            "readback_mismatch",
            "Inspect the recorded message IDs. Do not resend.",
        ));
    }
    let confirmed = rows
        .iter()
        .map(|m| {
            let mut v = json!({"id":m["id"].to_string(),"text":m["text"]});
            if out["scheduled"] == true {
                crate::scheduled::mark(&mut v, &m["time"]);
            }
            v
        })
        .collect::<Vec<_>>();
    out["delivery"] = json!("confirmed");
    Ok(json!({"readback":confirmed}))
}

// Only the transport decides when a request may have left this process.
// The batch retains every receipt before it prepares the next request.
async fn dispatch<'a>(
    out: &mut Value,
    room: i64,
    items: impl IntoIterator<Item = (&'a str, &'a str)>,
    mut submit: impl AsyncFnMut(&str, &str, &mut Value) -> Result<Value>,
    mut after: impl FnMut() -> Result<()>,
) -> Result<Vec<i32>> {
    let mut ids = vec![];
    for (kind, text) in items {
        let row = submit(kind, text, out).await?;
        record(out, row.clone(), kind, room)?;
        ids.push(
            row["id"]
                .as_i64()
                .and_then(|i| i32::try_from(i).ok())
                .ok_or_else(Error::usage)?,
        );
        after()?;
    }
    out["delivery"] = json!("sent_unverified");
    Ok(ids)
}

async fn update_archive_edit(cfg: &Config, info: &Info, row: &Value, out: &mut Value) {
    if crate::archive::cache_edit_existing(cfg, info, row)
        .await
        .is_err()
    {
        out["archive"] = json!("not_updated");
    }
}
async fn update_archive_delete(cfg: &Config, info: &Info, id: i32, out: &mut Value) {
    if crate::archive::cache_delete_existing(cfg, info, &[id])
        .await
        .is_err()
    {
        out["archive"] = json!("not_updated");
    }
}
impl Account<'_> {
    pub async fn post(&self, a: &Request<'_>, chat: &Chat, out: &mut Value) -> Result<Value> {
        if let Some(id) = a.id {
            self.one(chat, id).await?;
        }
        let marker = self.cfg.state.join(chat.info.id.to_string());
        let file = match a.name {
            "voice" | "upload" => Some(("file", a.opt("caption").unwrap_or_default())),
            "poll" => Some(("poll", "")),
            "sticker" => Some(("sticker", "")),
            _ => None,
        };
        let items = file
            .into_iter()
            .chain(a.lines.iter().map(|t| ("line", t.as_str())));
        let ids = dispatch(
            out,
            chat.info.id,
            items,
            async |kind, text, out| {
                config::pace(&marker).await?;
                let mut input = input(a, text).reply_to(a.id);
                if kind == "sticker" {
                    input = input.media(self.sticker(&a.args).await?);
                }
                if kind == "poll" {
                    input = input.media(poll(&a.args));
                }
                if kind == "file" {
                    let path = &a.args[0];
                    let mp4 = a.name == "upload"
                        && std::path::Path::new(path)
                            .extension()
                            .is_some_and(|ext| ext.eq_ignore_ascii_case("mp4"));
                    let video = mp4.then(|| crate::video::attribute(path)).transpose()?;
                    let data = self.c.upload_file(path).await?;
                    input = if a.name == "voice" {
                        input
                            .mime_type("audio/ogg")
                            .document(data)
                            .attribute(Attribute::Voice {
                                duration: Duration::from_secs(a.duration),
                                waveform: None,
                            })
                    } else if let Some(attr) = video {
                        input.mime_type("video/mp4").document(data).attribute(attr)
                    } else {
                        match path
                            .rsplit('.')
                            .next()
                            .unwrap_or_default()
                            .to_ascii_lowercase()
                            .as_str()
                        {
                            "jpg" | "jpeg" | "png" => input.photo(data),
                            _ => input.document(data),
                        }
                    };
                }
                crate::scheduled::check_time(a.schedule)?;
                out["delivery"] = json!("unknown");
                let msg = self.c.send_message(chat.to, input).await?;

                Ok(self.row(&msg))
            },
            || config::defer(&marker, PAUSE),
        )
        .await?;
        if a.schedule.is_some() {
            let queue = self.queued(chat, Some(&ids)).await?;
            let rows = ids
                .iter()
                .filter_map(|id| queue.iter().find(|m| m["id"] == *id).cloned())
                .collect::<Vec<_>>();
            return verify(out, &rows, a.id);
        }
        let rows = self
            .c
            .get_messages_by_id(chat.to, &ids)
            .await?
            .iter()
            .flatten()
            .filter(|m| visible(m))
            .map(|m| self.row(m))
            .collect::<Vec<_>>();
        let result = verify(out, &rows, a.id)?;
        let _ = self.cfg.poke_watcher();
        Ok(result)
    }

    pub async fn change(&self, a: &Request<'_>, chat: &Chat, out: &mut Value) -> Result<Value> {
        let source = if a.name == "forward" {
            Some(
                crate::peer::resolve(&self.c, &self.me, &a.args[0], &self.cfg.policy, false)
                    .await?,
            )
        } else {
            None
        };
        if let Some(id) = a.id {
            if a.name == "delete" {
                crate::scheduled::guard_delete(&self.queued(chat, None).await?, id)?;
            }
            self.one(source.as_ref().unwrap_or(chat), id).await?;
        }
        let mut album = vec![];
        if a.name == "album" {
            for path in &a.args {
                album.push(InputMedia::new().photo(self.c.upload_file(path).await?));
            }
        }
        let marker = self.cfg.state.join(chat.info.id.to_string());
        config::pace(&marker).await?;
        out["delivery"] = json!("unknown");
        let id = a.id.unwrap_or_default();
        let result = match a.name {
            "mark-read" => {
                self.c.mark_as_read(chat.to).await?;
                json!({"marked":true})
            }
            "edit" => {
                self.c
                    .edit_message(chat.to, id, input(a, &a.lines[0]))
                    .await?;
                out["delivery"] = json!("sent_unverified");
                let m = self.one(chat, id).await?;
                let expected = if a.flag("markdown") {
                    grammers_client::parsers::parse_markdown_message(&a.lines[0]).0
                } else {
                    a.lines[0].clone()
                };
                if m.text().trim() != expected.trim() {
                    return Err(Error::new("readback_mismatch", "Check the edited message."));
                }
                let row = self.row(&m);
                update_archive_edit(self.cfg, &chat.info, &row, out).await;
                json!({"message":row})
            }
            "delete" => {
                let n = self.c.delete_messages(chat.to, &[id]).await?;
                update_archive_delete(self.cfg, &chat.info, id, out).await;
                json!({"id":id,"affected":n})
            }
            "pin" => {
                self.c.pin_message(chat.to, id).await?;
                json!({"pinned":id})
            }
            "react" => {
                let reaction = if a.args[1] == "-" {
                    InputReactions::remove()
                } else {
                    InputReactions::emoticon(&a.args[1])
                };
                match self.c.send_reactions(chat.to, id, reaction).await {
                    Err(e) if chat.info.own && e.is("PREMIUM_ACCOUNT_REQUIRED") => {
                        return Err(Error::new(
                            "premium_required",
                            "Saved Messages reactions are tags. Telegram Premium is required to use them.",
                        ));
                    }
                    result => result?,
                }
                json!({"reacted":id})
            }
            "album" | "forward" => {
                let (messages, count, kind) = if let Some(from) = source {
                    (
                        self.c.forward_messages(chat.to, &[id], from.to).await?,
                        1,
                        "forward",
                    )
                } else {
                    (
                        self.c.send_album(chat.to, album).await?,
                        a.args.len(),
                        "file",
                    )
                };
                let mut ids = vec![];
                for msg in messages.into_iter().flatten() {
                    ids.push(msg.id());
                    record(out, self.row(&msg), kind, chat.info.id)?;
                }
                if ids.len() != count {
                    out["delivery"] = json!("unknown");
                    return Err(Error::new(
                        "unconfirmed",
                        "Inspect the destination before retrying.",
                    ));
                }
                out["delivery"] = json!("sent_unverified");
                let rows = self
                    .c
                    .get_messages_by_id(chat.to, &ids)
                    .await?
                    .into_iter()
                    .flatten()
                    .filter(visible)
                    .map(|m| self.row(&m))
                    .collect::<Vec<_>>();
                let result = verify(out, &rows, None)?;
                let _ = self.cfg.poke_watcher();
                result
            }
            _ => return Err(Error::usage()),
        };
        out["delivery"] = json!("confirmed");
        config::defer(&marker, PAUSE)?;
        Ok(result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn row() -> Value {
        json!({"id":12,"chat_id":-42,"text":"note","reply_to":8,"media_type":"photo"})
    }
    #[tokio::test]
    async fn disconnect_during_second_request_is_not_retried() {
        let mut out = json!({"sent":[],"delivery":"not_started"});
        let mut calls = 0;
        let result = dispatch(
            &mut out,
            -42,
            [("line", "one"), ("line", "two"), ("line", "three")],
            async |_, _, out| {
                calls += 1;
                out["delivery"] = json!("unknown");
                if calls == 1 {
                    Ok(row())
                } else {
                    Err(Error::new("disconnected", "fixture"))
                }
            },
            || Ok(()),
        )
        .await;
        assert!(result.is_err());
        assert_eq!(calls, 2);
        assert_eq!(out["delivery"], "unknown");
        assert_eq!(out["sent"][0]["id"], 12);
    }
    #[test]
    fn scheduled_receipts_keep_their_namespace_on_failure_and_projection() {
        let mut out = json!({"sent":[],"scheduled":true,"scheduled_at":"2030-01-01T00:00:00Z"});
        record(&mut out, row(), "line", -42).unwrap();
        assert!(verify(&mut out, &[], None).is_err());
        assert_eq!(out["sent"][0]["scheduled_id"], "scheduled:12");
        let mut actual = row();
        actual["time"] = out["scheduled_at"].clone();
        out["readback"] = verify(&mut out, &[actual], None).unwrap()["readback"].clone();
        let root = crate::cli::cli()
            .try_get_matches_from(["tgram", "read", "me", "--fields", "text"])
            .unwrap();
        crate::output::project(&mut out, &root);
        for list in ["sent", "readback"] {
            assert_eq!(out[list][0]["scheduled"], true);
            assert_eq!(out[list][0]["scheduled_id"], "scheduled:12");
        }
        assert_eq!(out["sent"][0]["id"], 12);
        assert_eq!(out["readback"][0]["id"], "12");
    }
    #[test]
    fn partial_send_preserves_confirmed_ids() {
        let mut out = json!({"sent":[],"delivery":"unknown"});
        record(&mut out, row(), "line", -42).unwrap();
        out["delivery"] = json!("unknown");
        assert!(record(&mut out, row(), "line", -41).is_err());
        assert_eq!(out["delivery"], "unknown");
        assert_eq!(out["sent"][0]["id"], 12);
        assert_eq!(out["sent"].as_array().unwrap().len(), 1);
    }
    #[test]
    fn verify_peer_text_attachment_and_reply() {
        let mut out = json!({"sent":[]});
        record(&mut out, row(), "file", -42).unwrap();
        out["delivery"] = json!("sent_unverified");
        assert!(verify(&mut out, &[], Some(8)).is_err());
        for field in ["id", "chat_id", "text", "media_type", "reply_to"] {
            let mut changed = row();
            changed[field] = Value::Null;
            assert_eq!(
                verify(&mut out, &[changed], Some(8)).unwrap_err().0["code"],
                "readback_mismatch"
            );
            assert_eq!(out["delivery"], "sent_unverified");
        }
        assert_eq!(
            verify(&mut out, &[row()], Some(8)).unwrap()["readback"][0]["id"],
            "12"
        );
        assert_eq!(out["delivery"], "confirmed");
    }

    #[tokio::test]
    async fn own_archive_command_failures_set_not_updated() {
        let root = tempfile::tempdir().unwrap();
        let cfg = Config {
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
        let seed = crate::archive::cache_open(&cfg).await.unwrap();
        crate::archive::cache_put(
            &seed,
            &info,
            10,
            Some(json!({"id":10,"chat_id":-42,"text":"old"})),
        )
        .await
        .unwrap();
        seed.execute(
            "CREATE TRIGGER fail_edit BEFORE UPDATE ON messages
             BEGIN SELECT RAISE(ABORT,'fail'); END",
            (),
        )
        .await
        .unwrap();
        let mut out = json!({"delivery":"confirmed"});
        update_archive_edit(
            &cfg,
            &info,
            &json!({"id":10,"chat_id":-42,"text":"edited"}),
            &mut out,
        )
        .await;
        assert_eq!(out["archive"], "not_updated");
        assert_eq!(out["delivery"], "confirmed");
        seed.execute("DROP TRIGGER fail_edit", ()).await.unwrap();
        seed.execute(
            "CREATE TRIGGER fail_delete BEFORE DELETE ON messages
             BEGIN SELECT RAISE(ABORT,'fail'); END",
            (),
        )
        .await
        .unwrap();
        let mut out = json!({"delivery":"confirmed"});
        update_archive_delete(&cfg, &info, 10, &mut out).await;
        assert_eq!(out["archive"], "not_updated");
        assert_eq!(out["delivery"], "confirmed");
    }
}
