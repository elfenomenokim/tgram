use crate::{Error, Result, config::Config, peer::normalize};
use clap::{Arg, ArgAction, ArgMatches, Command, arg};
use serde_json::{Value, json};
use std::path::Path;

pub fn cli() -> Command {
    build(None)
}
pub fn entry() -> Command {
    // Full help, global options first, MCP and completion generation retain
    // the complete command tree. Ordinary invocations build just one leaf.
    let arg = std::env::args_os().nth(1);
    build(
        arg.as_ref()
            .and_then(|s| s.to_str())
            .filter(|s| !s.starts_with('-') && *s != "help"),
    )
}
fn option_token(raw: &str) -> Option<String> {
    let token = raw
        .trim()
        .split(['=', ' ', '\t', '\n'])
        .next()
        .filter(|s| !s.is_empty())?;
    if token.len() < 2 || token.len() > 64 || !token.starts_with('-') {
        return None;
    }
    if !token.starts_with("--")
        && !(token.starts_with('-') && token.as_bytes().get(1).is_some_and(u8::is_ascii_alphabetic))
    {
        return None;
    }
    if token.starts_with("---") {
        return None;
    }
    let body = token.trim_start_matches('-');
    if body.is_empty()
        || !body
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
        || !body.bytes().any(|b| b.is_ascii_alphabetic())
    {
        return None;
    }
    Some(token.to_owned())
}
fn command_word(raw: &str) -> Option<String> {
    let word = raw.trim();
    if word.is_empty()
        || word.len() > 32
        || !word
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    {
        return None;
    }
    Some(word.to_owned())
}
fn first_invocation_word() -> Option<String> {
    const VALUE_OPTIONS: &[&str] = &[
        "--fields",
        "--max-text",
        "--flood-wait",
        "--config",
        "--profile",
    ];
    let mut args = std::env::args_os().skip(1);
    while let Some(arg) = args.next() {
        let Some(s) = arg.to_str() else { continue };
        if s == "--" {
            return args.next().and_then(|x| x.to_str().map(str::to_owned));
        }
        if s.starts_with('-') {
            if VALUE_OPTIONS.contains(&s) {
                let _ = args.next();
            }
            continue;
        }
        return Some(s.to_owned());
    }
    None
}
fn invoked_subcommand() -> Option<String> {
    let word = first_invocation_word()?;
    cli()
        .get_subcommands()
        .find(|c| c.get_name() == word)
        .map(|c| c.get_name().to_owned())
}
fn edit_distance(a: &str, b: &str) -> usize {
    let b = b.chars().collect::<Vec<_>>();
    let mut row = (0..=b.len()).collect::<Vec<_>>();
    for (i, ca) in a.chars().enumerate() {
        let mut prev = row[0];
        row[0] = i + 1;
        for (j, cb) in b.iter().enumerate() {
            let old = row[j + 1];
            row[j + 1] = if ca == *cb {
                prev
            } else {
                1 + prev.min(row[j]).min(row[j + 1])
            };
            prev = old;
        }
    }
    row[b.len()]
}
fn closest_subcommand(input: &str) -> Option<String> {
    cli()
        .get_subcommands()
        .map(|c| (edit_distance(input, c.get_name()), c.get_name().to_owned()))
        .filter(|(distance, _)| *distance <= 2)
        .min_by_key(|(distance, _)| *distance)
        .map(|(_, name)| name)
}
pub fn usage_error(e: &clap::Error) -> Error {
    use clap::error::{ContextKind, ContextValue, ErrorKind};
    let single = |kind: ContextKind| match e.get(kind)? {
        ContextValue::String(s) => Some(s.clone()),
        _ => None,
    };
    let many = |kind: ContextKind| match e.get(kind)? {
        ContextValue::Strings(v) => v.first().cloned(),
        ContextValue::String(s) => Some(s.clone()),
        _ => None,
    };
    let sub = invoked_subcommand();
    let add_sub = |d: &mut String| {
        if let Some(sub) = &sub {
            d.push_str(" for subcommand ");
            d.push_str(sub);
        }
    };
    let mut detail = match e.kind() {
        ErrorKind::UnknownArgument => {
            let mut d = match single(ContextKind::InvalidArg)
                .as_deref()
                .and_then(option_token)
            {
                Some(o) => format!("Unknown option {o}"),
                None => "Unknown argument".to_owned(),
            };
            add_sub(&mut d);
            if let Some(sug) = single(ContextKind::SuggestedArg)
                .as_deref()
                .and_then(option_token)
            {
                d.push_str(". Closest valid option: ");
                d.push_str(&sug);
            }
            d
        }
        ErrorKind::InvalidSubcommand => {
            let mut d = "Unknown subcommand".to_owned();
            let suggestion = many(ContextKind::SuggestedSubcommand)
                .and_then(|s| command_word(&s))
                .or_else(|| first_invocation_word().and_then(|s| closest_subcommand(&s)));
            if let Some(sug) = suggestion {
                d.push_str(". Closest valid subcommand: ");
                d.push_str(&sug);
            }
            d
        }
        ErrorKind::MissingRequiredArgument => {
            let mut d = match single(ContextKind::InvalidArg)
                .as_deref()
                .and_then(option_token)
            {
                Some(o) => format!("Missing required option {o}"),
                None => "Missing required argument".to_owned(),
            };
            add_sub(&mut d);
            d
        }
        ErrorKind::InvalidValue | ErrorKind::ValueValidation | ErrorKind::NoEquals => {
            let mut d = match single(ContextKind::InvalidArg)
                .as_deref()
                .and_then(option_token)
            {
                Some(o) => format!("Invalid value for option {o}"),
                None => "Invalid value".to_owned(),
            };
            add_sub(&mut d);
            d
        }
        ErrorKind::ArgumentConflict => {
            let mut d = match single(ContextKind::InvalidArg)
                .as_deref()
                .and_then(option_token)
            {
                Some(o) => format!("Conflicting option {o}"),
                None => "Conflicting options".to_owned(),
            };
            add_sub(&mut d);
            d
        }
        _ => {
            let mut d = "Invalid arguments".to_owned();
            add_sub(&mut d);
            d
        }
    };
    detail.push('.');
    Error::new(
        "usage",
        &format!("Invalid arguments. See tgram --help. {detail}"),
    )
}
fn build(only: Option<&str>) -> Command {
    let mut root = Command::new("tgram")
        .version(env!("CARGO_PKG_VERSION"))
        .about("Unofficial Telegram CLI. JSON when piped; login only at your terminal.")
        .subcommand_required(true)
        .arg(arg!(--fields <COLUMNS> "Comma-separated row fields").global(true))
        .arg(
            arg!(--"max-text" <N> "Maximum total message characters per response")
                .value_parser(clap::value_parser!(usize))
                .global(true),
        )
        .subcommand(
            Command::new("completions")
                .about("Generate shell completions")
                .arg(arg!(<SHELL>).value_parser(clap::value_parser!(clap_complete::Shell))),
        )
        .subcommand(Command::new("mcp").about("Start a read-only MCP stdio server"))
        .arg(
            arg!(--yaml "Output YAML for a one-shot command")
                .global(true)
                .conflicts_with("json"),
        )
        .arg(arg!(--json "Print JSON even on a terminal").global(true))
        .arg(
            arg!(--"flood-wait" <SECONDS> "Wait once on short read throttles (0 disables, max 5)")
                .global(true)
                .value_parser(clap::value_parser!(u32).range(0..=5))
                .default_value("5"),
        )
        .arg(arg!(--config <FILE> "Use this TOML profile").global(true))
        .arg(arg!(--profile <NAME> "Choose a local account").global(true))
        .arg(arg!(--"no-wait" "Return busy immediately when the session lock is held").global(true))
        .arg(arg!(--"read-only" "Reject Telegram writes before connecting").global(true));
    for (name, about, usage) in [
        ("login", "Sign in at a private terminal", ""),
        ("logout", "Revoke this login", ""),
        ("whoami", "Show the current identity", ""),
        ("chats", "List recent conversations", ""),
        ("read", "Read newest messages first", "PEER"),
        (
            "search",
            "Search one conversation or all dialogs",
            "[PEER] QUERY",
        ),
        ("watch", "Stream new messages as JSON lines", "PEER"),
        ("send", "Send plain text", "PEER [TEXT]"),
        ("reply", "Reply to one message", "PEER ID TEXT"),
        ("upload", "Upload one file", "PEER FILE"),
        ("unread", "List chats with unread messages", ""),
        ("contacts", "List contacts without phone numbers", ""),
        ("members", "List visible members", "PEER"),
        (
            "message",
            "Get one message, optionally with neighbors",
            "PEER ID | T.ME-LINK",
        ),
        ("thread", "List replies to a message", "PEER ID"),
        ("comments", "Read a channel post's discussion", "PEER ID"),
        ("topics", "List forum topics", "PEER"),
        (
            "download",
            "Resume a download to a new file",
            "PEER ID FILE",
        ),
        ("edit", "Replace the text or caption", "PEER ID TEXT"),
        (
            "delete",
            "Delete a delivered message for everyone",
            "PEER ID",
        ),
        (
            "scheduled",
            "List the scheduled queue (separate IDs)",
            "PEER",
        ),
        (
            "cancel",
            "Remove a queued message, not a delivered message",
            "PEER scheduled:ID",
        ),
        (
            "reschedule",
            "Change only the scheduled delivery time",
            "PEER scheduled:ID",
        ),
        (
            "forward",
            "Forward one message to the destination",
            "DESTINATION SOURCE ID",
        ),
        (
            "react",
            "Set a reaction or use - to remove",
            "PEER ID EMOJI",
        ),
        ("pin", "Pin a message", "PEER ID"),
        ("mark-read", "Mark this conversation read", "PEER"),
        ("album", "Send two to ten photos", "PEER PHOTO PHOTO ..."),
        ("voice", "Send Ogg Opus audio as a voice note", "PEER FILE"),
        (
            "poll",
            "Create an anonymous single-choice poll",
            "PEER QUESTION OPTION OPTION ...",
        ),
        (
            "sync",
            "Archive a page per chat or all unread dialogs",
            "PEER ...",
        ),
        (
            "daemon",
            "Repeat read-only sync; unlock between runs",
            "PEER ...",
        ),
        ("prune", "Keep the newest N cached messages per chat", ""),
        ("top", "Top senders in the local archive", ""),
        ("timeline", "Local message counts by UTC day or hour", ""),
        ("folders", "List Telegram chat folders", ""),
        ("folder-create", "Create a personal folder", "NAME PEER ..."),
        (
            "folder-delete",
            "Remove a personal folder, not its chats",
            "ID",
        ),
        (
            "folder-add",
            "Include a chat in a personal folder",
            "PEER ID",
        ),
        (
            "folder-remove",
            "Remove a chat from a personal folder",
            "PEER ID",
        ),
        ("archive", "Move a chat to Archived Chats", "PEER"),
        ("unarchive", "Return a chat to the main list", "PEER"),
        (
            "mute",
            "Mute notifications indefinitely or for seconds",
            "PEER",
        ),
        ("unmute", "Re-enable notifications", "PEER"),
        (
            "join",
            "Join a public chat or private invite link",
            "@HANDLE | t.me/+HASH",
        ),
        ("invite", "List or create invite links for a chat", "PEER"),
        (
            "create-group",
            "Create a group and print its chat ID",
            "TITLE",
        ),
        (
            "create-channel",
            "Create a broadcast channel and print its chat ID",
            "TITLE",
        ),
        ("leave", "Leave a group or channel", "PEER"),
        (
            "delete-chat",
            "Delete a group or channel you created, for everyone",
            "PEER",
        ),
        ("ban", "Ban one member", "GROUP USER"),
        ("unban", "Clear restrictions for one member", "GROUP USER"),
        ("kick", "Remove a member, allowing rejoin", "GROUP USER"),
        (
            "promote",
            "Replace admin rights with pin and delete permissions",
            "GROUP USER",
        ),
        ("demote", "Remove admin rights", "GROUP USER"),
        (
            "ui",
            "Browse, play voice messages and reply in a terminal",
            "",
        ),
        ("stickers", "List packs or search stickers", ""),
        (
            "sticker",
            "Send a sticker by pack and exact document ID",
            "PEER PACK ID",
        ),
        ("find", "Search the local archive", "QUERY"),
        ("export", "Export the archive to a new file", "FILE"),
    ] {
        if only.is_some_and(|s| s != name) {
            continue;
        }
        let mut cmd = Command::new(name).about(about);
        if !usage.is_empty() {
            cmd = cmd
                .arg(
                    Arg::new("args")
                        .value_name(usage)
                        .num_args(0..)
                        .allow_negative_numbers(true),
                )
                .arg(
                    arg!(--chat <PEER> "Alternative to positional PEER")
                        .allow_negative_numbers(true),
                );
        }
        if matches!(name, "top" | "timeline") {
            cmd = cmd
                .arg(
                    Arg::new("args")
                        .value_name("PEER")
                        .num_args(0..=1)
                        .allow_negative_numbers(true),
                )
                .arg(
                    arg!(--chat <PEER> "Only this chat ID, or an exact peer with --sync")
                        .allow_negative_numbers(true),
                )
                .arg(arg!(--sync "Sync this chat once before the local query"));
        } else if name == "prune" {
            cmd =
                cmd.arg(arg!(--chat <ID> "Only this marked chat ID").allow_negative_numbers(true));
        }
        if matches!(name, "folder-create" | "folder-delete") {
            cmd = cmd.mut_arg("chat", |x| x.hide(true));
        }
        if name == "find" {
            cmd = cmd.mut_arg("chat", |x| {
                x.help("Only this chat ID, or a peer with --sync")
            });
        } else if name == "export" {
            cmd = cmd.mut_arg("chat", |x| x.help("Only this marked chat ID"));
        }
        if matches!(name, "read" | "search") {
            cmd = cmd
                .arg(arg!(--from <ID> "Filter by marked sender ID").allow_negative_numbers(true))
                .arg(arg!(--before <DATE> "Exclusive ISO upper bound"))
                .arg(arg!(--media <TYPE> "Filter by media_type"))
                .arg(arg!(--"scan-limit" <N> "Inspect at most N candidates (1..10000; default 1000)"))
                .arg(arg!(--since <CUTOFF> "Exclusive ID or ISO date/time; default UTC"));
        }
        if matches!(name, "send" | "reply" | "upload" | "voice" | "poll") {
            cmd = cmd
                .arg(arg!(--silent "Send without sound"))
                .arg(arg!(--schedule <DATE> "Deliver later (ISO timestamp)"));
        }
        if matches!(name, "send" | "reply" | "upload" | "voice" | "edit") {
            cmd = cmd.arg(arg!(--markdown "Parse Markdown formatting"));
        }
        if needs_yes(name) || matches!(name, "invite" | "create-group" | "create-channel") {
            cmd = cmd.arg(arg!(--yes "Confirm this change"));
        }
        if matches!(
            name,
            "read"
                | "watch"
                | "scheduled"
                | "chats"
                | "search"
                | "contacts"
                | "members"
                | "sync"
                | "daemon"
                | "stickers"
                | "ui"
                | "top"
                | "timeline"
                | "find"
                | "thread"
                | "comments"
                | "topics"
                | "unread"
        ) {
            cmd = cmd.arg(arg!(--limit <N> "1..100; watch has no maximum"));
        }
        if matches!(name, "sync" | "daemon") {
            cmd = cmd
                .arg(
                    arg!(--parallel <N> "Maximum simultaneous chat fetches (1..4)")
                        .value_parser(clap::value_parser!(u32).range(1..=4))
                        .default_value("1"),
                )
                .arg(
                    arg!(--unread "All permitted unread dialogs instead of explicit peers")
                        .conflicts_with_all(["args", "chat"]),
                );
        }
        if is_write(name) || matches!(name, "sync" | "invite" | "create-group" | "create-channel") {
            cmd = cmd.arg(arg!(--"dry-run" "Validate locally without resolving peers"));
        }
        if matches!(name, "send" | "upload") {
            cmd = cmd.arg(
                arg!(--line <TEXT> "An additional separate message").action(ArgAction::Append),
            );
        }
        cmd = match name {
            "reschedule" => cmd.arg(arg!(--schedule <DATE> "New ISO delivery time").required(true)),
            "login" => cmd.arg(arg!(--qr "Scan a one-time QR in a private terminal instead of entering a phone code")),
            "message" => cmd.arg(arg!(--context <N> "Up to 49 neighbors per side")),
            "export" => cmd.arg(
                arg!(--format <STYLE>)
                    .value_parser(["jsonl", "markdown"])
                    .default_value("jsonl"),
            ),
            "voice" => cmd
                .arg(arg!(--duration <SECONDS> "Duration of the recording").required(true))
                .arg(arg!(--caption <TEXT>)),
            "invite" => cmd.arg(arg!(--create "Create one new invite link")),
            "create-group" => cmd
                .arg(arg!(--about <TEXT> "Group description"))
                .arg(
                    arg!(--user <PEER> "Add this user; repeatable")
                        .action(ArgAction::Append)
                        .allow_negative_numbers(true),
                ),
            "create-channel" => cmd.arg(arg!(--about <TEXT> "Channel description")),
            "chats" => cmd.arg(arg!(--unread "Only conversations with unread messages")),
            "mute"=>cmd.arg(arg!(--duration <SECONDS> "Positive seconds, up to 2147483647")),
            "stickers"=>cmd.arg(arg!(--pack <NAME> "One sticker pack by short name").conflicts_with("emoji")).arg(arg!(--emoji <EMOJI> "Search stickers by emoji")),
            "prune"=>cmd.arg(arg!(--keep <N> "Newest messages to retain per chat").required(true)),
            "find"=>cmd
                .arg(arg!(--regex "Use a regular expression instead of literal text"))
                .arg(arg!(--sync "Sync this exact chat before searching")),
            "timeline"=>cmd.arg(arg!(--by <UNIT> "UTC grouping").value_parser(["day","hour"]).default_value("day")),
            "daemon"=>cmd.arg(arg!(--interval <SECONDS> "Seconds between runs (30..86400)").value_parser(clap::value_parser!(u64).range(30..=86400)).default_value("300"))
                .arg(arg!(--cycles <N> "Exit after N successful rounds").value_parser(clap::value_parser!(u64).range(1..))),
            "sync" => cmd
                .arg(arg!(--keep <N> "Prune each synced chat to this many newest messages").conflicts_with("backfill"))
                .arg(arg!(--yes "Confirm local retention pruning"))
                .arg(arg!(--backfill "Resume the next older page").conflicts_with("refresh"))
                .arg(arg!(--refresh "Recheck the most recent archived IDs for edits and deletions")),
            "watch" => cmd
                .arg(arg!(--timeout <SECONDS> "Stop after this many seconds"))
                .arg(arg!(--exec <PROGRAM> "Pass one JSON event on stdin; no shell"))
                .arg(arg!(--after <ID> "Resume after a message ID"))
                .arg(arg!(--cache "Store watched messages in the local archive")),
            "send" => cmd.arg(arg!(--text <TEXT> "Alternative to positional TEXT")),
            "upload" => cmd.arg(arg!(--caption <TEXT> "File caption")),
            _ => cmd,
        };
        root = root.subcommand(cmd);
    }
    root
}

fn managed(name: &str) -> bool {
    matches!(
        name,
        "archive"
            | "cancel"
            | "reschedule"
            | "unarchive"
            | "mute"
            | "unmute"
            | "join"
            | "leave"
            | "delete-chat"
            | "ban"
            | "unban"
            | "kick"
            | "promote"
            | "demote"
            | "sticker"
            | "folder-add"
            | "folder-remove"
            | "folder-create"
            | "folder-delete"
            | "prune"
    )
}
pub fn is_write(name: &str) -> bool {
    managed(name)
        || matches!(
            name,
            "login"
                | "logout"
                | "send"
                | "reply"
                | "upload"
                | "delete"
                | "edit"
                | "pin"
                | "mark-read"
                | "react"
                | "poll"
                | "album"
                | "voice"
                | "forward"
        )
}
fn needs_yes(name: &str) -> bool {
    managed(name)
        || matches!(
            name,
            "logout" | "delete" | "edit" | "mark-read" | "pin" | "forward"
        )
}
fn link(s: &str) -> Result<(String, String)> {
    let url = s
        .strip_prefix("https://")
        .unwrap_or(s)
        .strip_prefix("t.me/")
        .ok_or_else(Error::usage)?;
    let fields = url
        .split(['?', '#'])
        .next()
        .unwrap()
        .trim_end_matches('/')
        .split('/')
        .collect::<Vec<_>>();
    let (peer, id) = match fields.as_slice() {
        ["c", channel, id] | ["c", channel, _, id] => {
            let n = positive::<i64>(channel)?;
            let marked = (-1_000_000_000_000i64)
                .checked_sub(n)
                .ok_or_else(Error::usage)?;
            (marked.to_string(), id)
        }
        [username, id] | [username, _, id]
            if username
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || c == b'_') =>
        {
            (format!("@{username}"), id)
        }
        _ => return Err(Error::usage()),
    };
    Ok((peer, positive::<i32>(id)?.to_string()))
}
fn invite_hash(raw: &str) -> Result<Option<String>> {
    let s = raw
        .strip_prefix("https://")
        .or_else(|| raw.strip_prefix("http://"))
        .unwrap_or(raw);
    let Some(rest) = s.strip_prefix("t.me/") else {
        return Ok(None);
    };
    let path = rest
        .split(['?', '#'])
        .next()
        .unwrap_or_default()
        .trim_end_matches('/');
    let hash = path
        .strip_prefix("joinchat/")
        .or_else(|| path.strip_prefix('+'));
    match hash {
        Some(h)
            if !h.is_empty()
                && h.len() <= 128
                && h.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-') =>
        {
            Ok(Some(h.to_owned()))
        }
        _ => Err(Error::usage()),
    }
}
fn positive<T: std::str::FromStr + Default + PartialOrd>(v: &str) -> Result<T> {
    v.parse()
        .ok()
        .filter(|n| *n > T::default())
        .ok_or_else(Error::usage)
}

pub fn timestamp(v: &str) -> Result<jiff::Timestamp> {
    v.parse()
        .or_else(|_| {
            v.parse::<jiff::civil::DateTime>()?
                .in_tz("UTC")
                .map(|t| t.timestamp())
        })
        .or_else(|_| {
            v.parse::<jiff::civil::Date>()?
                .at(0, 0, 0, 0)
                .in_tz("UTC")
                .map(|t| t.timestamp())
        })
        .map_err(|_| Error::usage())
}

pub struct Request<'a> {
    pub name: &'a str,
    pub flags: &'a ArgMatches,
    pub peer: Option<String>,
    pub args: Vec<String>,
    pub limit: usize,
    pub scan_limit: usize,
    pub after: i32,
    pub since: Option<jiff::Timestamp>,
    pub timeout: Option<u64>,
    pub id: Option<i32>,
    pub lines: Vec<String>,
    pub context: usize,
    pub from: Option<i64>,
    pub before: Option<jiff::Timestamp>,
    pub schedule: Option<std::time::SystemTime>,
    pub duration: u64,
    pub invite: Option<String>,
    pub users: Vec<String>,
}
impl<'a> Request<'a> {
    pub fn opt(&self, key: &str) -> Option<&str> {
        self.flags
            .try_get_one::<String>(key)
            .ok()
            .flatten()
            .map(String::as_str)
    }
    pub fn flag(&self, key: &str) -> bool {
        self.flags
            .try_get_one::<bool>(key)
            .ok()
            .flatten()
            .copied()
            .unwrap_or(false)
    }
    pub fn writes(&self) -> bool {
        is_write(self.name)
            || (self.name == "invite" && self.flag("create"))
            || matches!(self.name, "create-group" | "create-channel")
    }
    pub fn parse(root: &'a ArgMatches, cfg: &Config) -> Result<Self> {
        let (name, flags) = root.subcommand().ok_or_else(Error::usage)?;
        let mut a = Self {
            name,
            flags,
            peer: None,
            args: flags
                .try_get_many::<String>("args")
                .ok()
                .flatten()
                .into_iter()
                .flatten()
                .cloned()
                .collect(),
            limit: if name == "watch" { usize::MAX } else { 20 },
            scan_limit: 1000,
            after: 0,
            since: None,
            timeout: None,
            id: None,
            lines: vec![],
            context: 0,
            from: None,
            before: None,
            schedule: None,
            duration: 0,
            invite: None,
            users: flags
                .try_get_many::<String>("user")
                .ok()
                .flatten()
                .into_iter()
                .flatten()
                .cloned()
                .collect(),
        };
        if let Some(n) = a.opt("limit") {
            a.limit = positive(n)?;
            if name != "watch" && a.limit > 100 {
                return Err(Error::usage());
            }
        }
        if let Some(n) = a.opt("scan-limit") {
            a.scan_limit = positive(n)?;
            if a.scan_limit > 10_000 {
                return Err(Error::usage());
            }
        }
        a.timeout = a.opt("timeout").map(positive).transpose()?;
        if let Some(cut) = a.opt("since") {
            if cut.bytes().all(|x| x.is_ascii_digit()) {
                a.after = positive(cut)?;
            } else {
                a.since = Some(timestamp(cut)?);
            }
        }
        a.context = a
            .opt("context")
            .unwrap_or("0")
            .parse()
            .map_err(|_| Error::usage())?;
        if a.context > 49 {
            return Err(Error::usage());
        }
        a.from = a
            .opt("from")
            .map(|s| normalize(s).parse())
            .transpose()
            .map_err(|_| Error::usage())?;
        a.before = a.opt("before").map(timestamp).transpose()?;
        if let Some(cut) = a.opt("after") {
            a.after = positive(cut)?;
        }
        if let Some(t) = a.opt("schedule") {
            let t = timestamp(t)?;
            if t <= jiff::Timestamp::now() || t.as_second() > i64::from(i32::MAX) {
                return Err(Error::usage());
            }
            a.schedule = Some(t.into());
        }
        if let Some(v) = a.opt("duration") {
            a.duration = if name == "mute" {
                u64::from(positive::<i32>(v)?.unsigned_abs())
            } else {
                u64::from(positive::<u16>(v)?)
            };
        }
        if name == "message" && a.args.len() == 1 && a.opt("chat").is_none() {
            let (peer, id) = link(&a.args[0])?;
            a.args = vec![peer, id];
        }
        if let Some(keep) = a.opt("keep") {
            positive::<i64>(keep)?;
            if !a.flag("dry-run") {
                if cfg.read_only || a.flag("read-only") {
                    return Err(Error::new("read_only", "Pruning disabled."));
                }
                if !a.flag("yes") {
                    return Err(Error::new(
                        "confirmation_required",
                        "Use --yes to prune the local archive.",
                    ));
                }
            }
        }
        if matches!(name, "folder-create" | "folder-delete") && a.opt("chat").is_some() {
            return Err(Error::usage());
        }
        if matches!(name, "find" | "top" | "timeline") && a.flag("sync") {
            let chat = a.opt("chat").map(str::to_owned);
            let s = match chat {
                Some(c) if name == "find" || a.args.is_empty() => c,
                Some(_) => return Err(Error::usage()),
                None if name == "find" => {
                    if a.args.len() != 2 {
                        return Err(Error::usage());
                    }
                    a.args.remove(0)
                }
                None => {
                    if a.args.len() != 1 {
                        return Err(Error::usage());
                    }
                    a.args.remove(0)
                }
            };
            let s = normalize(&s);
            if s.is_empty() {
                return Err(Error::usage());
            }
            cfg.policy.precheck(s, false)?;
            a.peer = Some(s.to_owned());
        } else if matches!(name, "find" | "export" | "top" | "timeline" | "prune") {
            if let Some(c) = a.opt("chat") {
                a.peer = Some(
                    normalize(c)
                        .parse::<i64>()
                        .map_err(|_| Error::usage())?
                        .to_string(),
                );
            }
        } else if matches!(name, "sync" | "daemon") {
            if let Some(p) = a.opt("chat") {
                a.args.insert(0, p.to_owned());
            }
            if a.args.is_empty() != a.flag("unread") {
                return Err(Error::usage());
            }
            for s in &a.args {
                if normalize(s).is_empty() {
                    return Err(Error::usage());
                }
                cfg.policy.precheck(s, false)?;
            }
        } else if !matches!(
            name,
            "login"
                | "logout"
                | "whoami"
                | "chats"
                | "unread"
                | "contacts"
                | "folders"
                | "folder-create"
                | "folder-delete"
                | "create-group"
                | "create-channel"
                | "ui"
                | "stickers"
        ) {
            let p = if let Some(p) = a.opt("chat") {
                Some(p.to_owned())
            } else if name == "search" && a.args.len() == 1 {
                None
            } else if !a.args.is_empty() {
                Some(a.args.remove(0))
            } else {
                return Err(Error::usage());
            };
            if let Some(p) = p {
                if name == "join"
                    && let Some(hash) = invite_hash(&p)?
                {
                    a.invite = Some(hash);
                } else {
                    let s = normalize(&p);
                    if s.is_empty() {
                        return Err(Error::usage());
                    }
                    let write = is_write(name) || (name == "invite" && a.flag("create"));
                    cfg.policy.precheck(s, write)?;
                    a.peer = Some(s.to_owned());
                }
            }
        }
        match name {
            "sync" | "daemon" => {}
            "folder-create" => {
                if a.args.len() < 2
                    || a.args[0].trim().is_empty()
                    || a.args[0].encode_utf16().count() > 12
                {
                    return Err(Error::usage());
                }
                for p in &a.args[1..] {
                    if p.trim().is_empty() {
                        return Err(Error::usage());
                    }
                    cfg.policy.precheck(p, true)?;
                }
            }
            "folder-add" | "folder-remove" | "folder-delete" => {
                if a.args.len() != 1 {
                    return Err(Error::usage());
                }
                a.id = Some(positive(&a.args[0])?);
                if a.id.is_none_or(|id| id < 2) {
                    return Err(Error::usage());
                }
            }
            "ban" | "unban" | "kick" | "promote" | "demote" => {
                if a.args.len() != 1 || a.args[0].trim().is_empty() || a.args[0] == "me" {
                    return Err(Error::usage());
                }
                cfg.policy.precheck(&a.args[0], true)?;
            }
            "join" if a.invite.is_some() => {
                if a.peer.is_some() {
                    return Err(Error::usage());
                }
            }
            "join" if a.peer.as_ref().is_none_or(|s| !s.starts_with('@')) => {
                return Err(Error::usage());
            }
            "invite" if a.peer.is_none() || a.invite.is_some() => {
                return Err(Error::usage());
            }
            "create-group" | "create-channel" => {
                if a.args.len() != 1
                    || a.args[0].trim().is_empty()
                    || a.args[0].chars().count() > 128
                {
                    return Err(Error::usage());
                }
                if a.opt("about").is_some_and(|s| s.chars().count() > 255) {
                    return Err(Error::usage());
                }
                if name == "create-group" {
                    for user in &a.users {
                        if user.trim().is_empty() {
                            return Err(Error::usage());
                        }
                        cfg.policy.precheck(user, true)?;
                    }
                } else if !a.users.is_empty() {
                    return Err(Error::usage());
                }
            }
            "sticker" => {
                if a.args.len() != 2 || a.args[0].trim().is_empty() {
                    return Err(Error::usage());
                }
                positive::<i64>(&a.args[1])?;
            }
            "search" | "find" | "export" if a.args.len() == 1 && !a.args[0].trim().is_empty() => {}
            "cancel" | "reschedule" => {
                let [id] = a.args.as_slice() else {
                    return Err(Error::usage());
                };
                a.id = Some(positive(id.strip_prefix("scheduled:").unwrap_or(id))?);
            }
            "delete" if a.args.first().is_some_and(|s| s.starts_with("scheduled:")) => {
                return Err(crate::scheduled::wrong_series());
            }
            "message" | "thread" | "comments" | "delete" | "pin" if a.args.len() == 1 => {
                a.id = Some(positive(&a.args[0])?)
            }
            "download" | "react" | "edit" if a.args.len() == 2 && !a.args[1].trim().is_empty() => {
                a.id = Some(positive(&a.args[0])?);
                if name == "edit" {
                    a.lines.push(a.args[1].clone());
                }
            }
            "forward" if a.args.len() == 2 && !a.args[0].trim().is_empty() => {
                cfg.policy.precheck(&a.args[0], false)?;
                a.id = Some(positive(&a.args[1])?);
            }
            "album" if (2..=10).contains(&a.args.len()) => {
                for f in &a.args {
                    file(f)?;
                }
            }
            "poll"
                if (3..=11).contains(&a.args.len())
                    && a.args.iter().enumerate().all(|(i, s)| {
                        !s.trim().is_empty() && s.chars().count() <= if i == 0 { 300 } else { 100 }
                    }) => {}
            "reply" if a.args.len() == 2 => {
                a.id = Some(positive(&a.args[0])?);
                a.lines.push(a.args[1].clone());
            }
            "send" if a.args.len() + usize::from(a.opt("text").is_some()) <= 1 => {
                if let Some(t) = a.opt("text").or_else(|| a.args.first().map(String::as_str)) {
                    a.lines.push(t.to_owned());
                }
            }
            "upload" | "voice" if a.args.len() == 1 => {
                file(&a.args[0])?;
                if a.opt("caption").unwrap_or_default().chars().count() > 1024 {
                    return Err(Error::new(
                        "invalid_caption",
                        "Caption exceeds 1024 characters.",
                    ));
                }
            }
            "search" | "reply" | "send" | "upload" | "voice" | "album" | "poll" | "edit"
            | "forward" | "react" | "pin" | "delete" | "message" | "thread" | "comments"
            | "download" | "find" | "export" => return Err(Error::usage()),
            _ if !a.args.is_empty() => return Err(Error::usage()),
            _ => {}
        }
        if name == "find" && a.flag("sync") && a.flag("regex") {
            crate::insights::pattern(&a.args[0])?;
        }
        if let Ok(Some(lines)) = flags.try_get_many::<String>("line") {
            a.lines.extend(lines.cloned());
        }
        if name == "send" && a.lines.is_empty() {
            return Err(Error::usage());
        }
        if a.lines.len() > 5
            || a.lines
                .iter()
                .any(|s| s.trim().is_empty() || s.chars().count() > 4096)
        {
            return Err(Error::new(
                "invalid_lines",
                "Use at most five nonempty messages of up to 4096 characters.",
            ));
        }
        if matches!(name, "login" | "logout") {
            cfg.refuse_watching(name)?;
        }
        let invite_preview = name == "join" && a.invite.is_some() && !a.flag("yes");
        if a.writes() && !a.flag("dry-run") && !invite_preview {
            if cfg.read_only || a.flag("read-only") {
                return Err(Error::new("read_only", "Writes are disabled."));
            }
            if (needs_yes(name)
                || (name == "invite" && a.flag("create"))
                || matches!(name, "create-group" | "create-channel"))
                && !a.flag("yes")
            {
                return Err(Error::new("confirmation_required", "Use --yes to confirm."));
            }
        }
        Ok(a)
    }
    pub fn preview(&self) -> Value {
        if self.name == "join" && self.invite.is_some() {
            json!({"dry_run":true,"command":"join","invite":true,"peer":null,"resolved":false})
        } else if self.name == "invite" {
            json!({"dry_run":true,"command":"invite","peer":self.peer,"create":self.flag("create"),"resolved":false})
        } else if matches!(self.name, "create-group" | "create-channel") {
            json!({
                "dry_run":true,
                "command":self.name,
                "kind":if self.name == "create-channel" { "channel" } else { "group" },
                "title":self.args.first(),
                "about":self.opt("about"),
                "users":self.users,
                "resolved":false
            })
        } else if managed(self.name) || self.name == "sync" {
            json!({"dry_run":true,"command":self.name,"peer":self.peer,"args":self.args,"keep":self.opt("keep"),"unread":self.flag("unread"),"duration":self.duration,"resolved":false})
        } else if matches!(self.name, "send" | "reply" | "upload") {
            json!({"dry_run":true,"peer":self.peer,"messages":self.lines.len(),"upload":self.name=="upload","resolved":false})
        } else {
            json!({"dry_run":true,"command":self.name,"peer":self.peer,"resolved":false})
        }
    }
}

#[test]
fn invite_links_are_parsed_without_echo() {
    assert_eq!(
        invite_hash("t.me/+AbCd_123-x").unwrap().as_deref(),
        Some("AbCd_123-x")
    );
    assert_eq!(
        invite_hash("https://t.me/joinchat/AbCd_123-x?x=1")
            .unwrap()
            .as_deref(),
        Some("AbCd_123-x")
    );
    assert!(invite_hash("@example").unwrap().is_none());
    let bad = "t.me/+SecretUnechoed!";
    let err = invite_hash(bad).unwrap_err();
    assert_eq!(err.0["code"], "usage");
    assert!(!err.0.to_string().contains("SecretUnechoed"));
}
#[test]
fn link_scope() {
    assert_eq!(
        link("https://t.me/example/12?single").unwrap(),
        ("@example".into(), "12".into())
    );
    assert_eq!(
        link("t.me/c/42/3/12").unwrap(),
        ("-1000000000042".into(), "12".into())
    );
    assert!(link("https://other.invalid/example/12").is_err());
}
fn file(path: &str) -> Result<()> {
    if Path::new(path)
        .metadata()
        .is_ok_and(|m| m.is_file() && m.len() > 0)
    {
        Ok(())
    } else {
        Err(Error::new(
            "invalid_file",
            "Upload requires one nonempty local file.",
        ))
    }
}
