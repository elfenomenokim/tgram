//! A line-oriented terminal screen. Network operations reuse the normal
//! policy, cursor, and verified reply paths, without a second client.
use crate::{
    Account, Error, Result,
    cli::{self, Request},
    network::{History, Offset, Telegram},
    output::plain,
    peer::{self, Chat},
};
use serde_json::{Value, json};
use std::{
    io::{self, BufRead, Write},
    process::Stdio,
};
use tokio::sync::mpsc;

struct Screen;
impl Drop for Screen {
    fn drop(&mut self) {
        let _ = write!(io::stderr(), "\x1b[?1049l");
    }
}
async fn prompt(lines: &mut mpsc::Receiver<String>, label: &str) -> Result<String> {
    write!(io::stderr(), "{label} ")?;
    Ok(lines.recv().await.unwrap_or_else(|| "q".into()))
}
fn short(s: &str) -> String {
    plain(s).chars().take(96).collect()
}
fn index(s: &str) -> Option<usize> {
    s.parse::<usize>().ok()?.checked_sub(1)
}
enum Action<'a> {
    Play { row: &'a Value, rate: Option<f64> },
    Reply { row: &'a Value, text: &'a str },
    BadPlay,
    Invalid,
}
const PLAY_HELP: &str = "Play rate must be from 0.5 to 2.0: play N [RATE]";

fn parse_rate(s: &str) -> Option<f64> {
    s.parse::<f64>()
        .ok()
        .filter(|rate| (0.5..=2.0).contains(rate))
}
fn players(rate: Option<f64>) -> &'static [&'static str] {
    if rate.is_some() {
        &["ffplay", "mpv", "afplay"]
    } else {
        &["ffplay", "mpv", "afplay", "paplay"]
    }
}
fn player_args(
    program: &str,
    rate: Option<f64>,
    file: &std::path::Path,
) -> Vec<std::ffi::OsString> {
    use std::ffi::OsString;
    let mut args: Vec<OsString> = match program {
        "ffplay" => ["-autoexit", "-nodisp", "-loglevel", "quiet"]
            .into_iter()
            .map(OsString::from)
            .collect(),
        "mpv" => ["--no-config", "--no-video", "--really-quiet"]
            .into_iter()
            .map(OsString::from)
            .collect(),
        _ => Vec::new(),
    };
    if let Some(rate) = rate {
        match program {
            "ffplay" => {
                args.push(OsString::from("-af"));
                args.push(OsString::from(format!("atempo={rate}")));
            }
            "mpv" => args.push(OsString::from(format!("--speed={rate}"))),
            "afplay" => {
                args.push(OsString::from("-r"));
                args.push(OsString::from(rate.to_string()));
            }
            _ => {}
        }
    }
    args.push(file.as_os_str().to_owned());
    args
}
fn action<'a>(rows: &'a [Value], line: &'a str) -> Action<'a> {
    let Some((verb, rest)) = line.trim().split_once(' ') else {
        return Action::Invalid;
    };
    match verb {
        "play" => {
            let mut parts = rest.split_whitespace();
            let Some(row) = parts.next().and_then(index).and_then(|i| rows.get(i)) else {
                return Action::Invalid;
            };
            if row["media_type"] != "voice" {
                return Action::Invalid;
            }
            let rate = match (parts.next(), parts.next(), parts.next()) {
                (None, _, _) => None,
                (Some(s), None, None) => match parse_rate(s) {
                    Some(rate) => Some(rate),
                    None => return Action::BadPlay,
                },
                _ => return Action::BadPlay,
            };
            Action::Play { row, rate }
        }
        "reply" => {
            let (n, text) = rest.split_once(' ').unwrap_or((rest, ""));
            let Some(row) = index(n).and_then(|i| rows.get(i)) else {
                return Action::Invalid;
            };
            if !text.trim().is_empty() && text.chars().count() <= 4096 {
                Action::Reply { row, text }
            } else {
                Action::Invalid
            }
        }
        _ => Action::Invalid,
    }
}

impl Account<'_> {
    async fn play(&self, chat: &Chat, id: i32, rate: Option<f64>) -> Result<()> {
        let message = self.one(chat, id).await?;
        if self.row(&message)["media_type"] != "voice" {
            return Err(Error::usage());
        }
        let media = message.media().ok_or_else(Error::usage)?;
        let file = tempfile::Builder::new().suffix(".ogg").tempfile()?;
        self.c.download_media(&media, file.path()).await?;
        for program in players(rate) {
            let status = tokio::process::Command::new(program)
                .args(player_args(program, rate, file.path()))
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .kill_on_drop(true)
                .status()
                .await;
            match status {
                Ok(s) if s.success() => return Ok(()),
                Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
                _ => break,
            }
        }
        Err(Error::new(
            "playback_failed",
            if rate.is_some() {
                "An installed player with Ogg Opus and playback-rate support is required."
            } else {
                "An installed player with Ogg Opus support is required."
            },
        ))
    }

    pub async fn ui(&self, a: &Request<'_>, out: &mut Value) -> Result<Value> {
        let (tx, mut lines) = mpsc::channel(1);
        std::thread::spawn(move || {
            for line in io::stdin()
                .lock()
                .lines()
                .map_while(std::result::Result::ok)
            {
                if tx.blocking_send(line).is_err() {
                    break;
                }
            }
        });
        let _screen = Screen;
        write!(io::stderr(), "\x1b[?1049h")?;
        let readonly = self.cfg.read_only || a.flag("read-only");
        let mut chats = self.chats(a).await?;
        let mut selected: Option<Chat> = None;
        let mut offsets = vec![Offset::default()];
        let mut note = String::new();
        loop {
            write!(io::stderr(), "\x1b[2J\x1b[H")?;
            if let Some(chat) = selected.as_ref() {
                eprintln!(
                    "tgram  /  {}{}",
                    short(&chat.info.name),
                    if readonly { "  [read only]" } else { "" }
                );
                let page = Telegram::room(self, chat)
                    .page(*offsets.last().unwrap(), a.limit, false)
                    .await?;
                let rows = page
                    .items
                    .into_iter()
                    .filter_map(|m| m.row)
                    .collect::<Vec<_>>();
                for (i, r) in rows.iter().enumerate() {
                    eprintln!(
                        "{:>2}  {}  {}  {}  {}",
                        i + 1,
                        r["time"].as_str().unwrap_or(""),
                        short(r["sender_name"].as_str().unwrap_or("")),
                        r["media_type"].as_str().unwrap_or(""),
                        short(r["text"].as_str().unwrap_or(""))
                    )
                }
                eprintln!("{}", std::mem::take(&mut note));
                let line = prompt(
                    &mut lines,
                    "older · newer · latest · play N · reply N TEXT · back · q >",
                )
                .await?;
                match line.trim() {
                    "q" => break,
                    "back" => {
                        selected = None;
                        offsets.truncate(1);
                    }
                    "older" => {
                        if let Some(next) = page.next {
                            offsets.push(next)
                        }
                    }
                    "newer" => {
                        if offsets.len() > 1 {
                            offsets.pop();
                        }
                    }
                    "latest" => offsets.truncate(1),
                    _ => {
                        let (row, play, reply) = match action(&rows, &line) {
                            Action::Invalid => {
                                note = "Choose a row on this page.".into();
                                continue;
                            }
                            Action::BadPlay => {
                                note = PLAY_HELP.into();
                                continue;
                            }
                            Action::Play { row, rate } => (row, Some(rate), None),
                            Action::Reply { row, text } => (row, None, Some(text)),
                        };
                        let id = row["id"]
                            .as_i64()
                            .and_then(|i| i32::try_from(i).ok())
                            .ok_or_else(Error::usage)?;
                        if let Some(rate) = play {
                            self.play(chat, id, rate).await?;
                            continue;
                        }
                        let Some(text) = reply else {
                            return Err(Error::usage());
                        };
                        if readonly || self.cfg.policy.check(&chat.info, true).is_err() {
                            note = "Replies are disabled here.".into();
                            continue;
                        }
                        let root = cli::cli()
                            .try_get_matches_from([
                                "tgram",
                                "reply",
                                &chat.info.id.to_string(),
                                &id.to_string(),
                                text,
                            ])
                            .map_err(|_| Error::usage())?;
                        let request = Request::parse(&root, self.cfg)?;
                        eprintln!(
                            "Reply to row {} in {}: {}",
                            id,
                            short(&chat.info.name),
                            plain(text)
                        );
                        if prompt(&mut lines, "Type send to confirm >").await? != "send" {
                            continue;
                        }
                        out["sent"] = json!([]);
                        out["delivery"] = json!("not_started");
                        out["chat"] = json!(chat.info);
                        self.post(&request, chat, out).await?;
                        note = "Reply confirmed.".into();
                        offsets.truncate(1);
                    }
                }
            } else {
                eprintln!("tgram  /  chats");
                let rows = chats["chats"].as_array().ok_or_else(Error::usage)?;
                for (i, r) in rows.iter().enumerate() {
                    eprintln!(
                        "{:>2}  {}  ({} unread)",
                        i + 1,
                        short(r["name"].as_str().unwrap_or("")),
                        r["unread"]
                    );
                }
                let line = prompt(&mut lines, "Chat number · refresh · q >").await?;
                match line.trim() {
                    "q" => break,
                    "refresh" => chats = self.chats(a).await?,
                    s => {
                        if let Some(row) = index(s).and_then(|i| rows.get(i)) {
                            let chat = peer::resolve(
                                &self.c,
                                &self.me,
                                &row["id"].to_string(),
                                &self.cfg.policy,
                                false,
                            )
                            .await?;
                            if row["id"] != chat.info.id {
                                return Err(Error::usage());
                            }
                            selected = Some(chat);
                        }
                    }
                }
            }
        }
        Ok(json!({"event":"end"}))
    }
}

#[test]
fn only_visible_rows_and_voice_can_be_selected() {
    let rows = [json!({"id":8,"media_type":"voice"}), json!({"id":9})];
    assert!(matches!(action(&rows, "play 0"), Action::Invalid));
    assert!(matches!(action(&rows, "play 2"), Action::Invalid));
    match action(&rows, "play 1") {
        Action::Play { row, rate } => {
            assert_eq!(row["id"], 8);
            assert!(rate.is_none());
        }
        _ => panic!(),
    }
    match action(&rows, "reply 2 hi there") {
        Action::Reply { row, text } => {
            assert_eq!(row["id"], 9);
            assert_eq!(text, "hi there");
        }
        _ => panic!(),
    }
    assert!(matches!(action(&rows, "reply 3 wrong"), Action::Invalid));
    assert!(!short("x\x1b[2J").contains('\x1b'));
}
#[test]
fn play_rate_is_checked_and_passed_to_supported_players() {
    let rows = [json!({"id":8,"media_type":"voice"})];
    for input in ["play 1 0.5", "play 1 1.5", "play 1 2.0"] {
        assert!(
            matches!(action(&rows, input), Action::Play { .. }),
            "{input}"
        );
    }
    let Action::Play { rate, .. } = action(&rows, "play 1 1.5") else {
        panic!();
    };
    assert_eq!(rate, Some(1.5));
    let strings = |args: Vec<std::ffi::OsString>| {
        args.into_iter()
            .map(|s| s.to_string_lossy().into_owned())
            .collect::<Vec<_>>()
    };
    assert_eq!(
        strings(player_args(
            "ffplay",
            Some(1.5),
            std::path::Path::new("voice.ogg")
        )),
        vec![
            "-autoexit",
            "-nodisp",
            "-loglevel",
            "quiet",
            "-af",
            "atempo=1.5",
            "voice.ogg"
        ]
    );
    assert_eq!(
        strings(player_args(
            "mpv",
            Some(1.5),
            std::path::Path::new("voice.ogg")
        )),
        vec![
            "--no-config",
            "--no-video",
            "--really-quiet",
            "--speed=1.5",
            "voice.ogg"
        ]
    );
    assert_eq!(
        strings(player_args(
            "afplay",
            Some(1.5),
            std::path::Path::new("voice.ogg")
        )),
        vec!["-r", "1.5", "voice.ogg"]
    );
    assert_eq!(
        strings(player_args(
            "afplay",
            None,
            std::path::Path::new("voice.ogg")
        )),
        vec!["voice.ogg"]
    );
    assert_eq!(players(Some(1.5)), ["ffplay", "mpv", "afplay"]);
    assert_eq!(players(None), ["ffplay", "mpv", "afplay", "paplay"]);
    let Action::Play { rate: None, .. } = action(&rows, "play 1") else {
        panic!();
    };
    assert_eq!(
        strings(player_args(
            "ffplay",
            None,
            std::path::Path::new("voice.ogg")
        )),
        vec!["-autoexit", "-nodisp", "-loglevel", "quiet", "voice.ogg"]
    );
    for input in [
        "play 1 0.49",
        "play 1 2.01",
        "play 1 fast",
        "play 1 1.5 extra",
    ] {
        assert!(matches!(action(&rows, input), Action::BadPlay), "{input}");
    }
    assert!(!PLAY_HELP.contains('\n'));
}
