#![forbid(unsafe_code)]

mod archive;
mod browse;
mod cli;
mod config;
mod insights;
mod manage;
mod mcp;
mod network;
mod output;
mod peer;
mod qr;
mod read;
mod scheduled;
mod send;
mod session;
mod ui;
mod video;
mod watch;

use crate::session::AppSession;
use cli::Request;
use config::Config;
use grammers_client::{
    Client, InvocationError, SenderPool, SignInError, peer::Peer, sender::ConnectionParams,
    session::storages::SqliteSession,
};
use serde_json::{Value, json};
use std::{
    io::{self, IsTerminal, Write},
    process::ExitCode,
    sync::Arc,
};

#[derive(Debug)]
struct Error(Value);
type Result<T> = std::result::Result<T, Error>;
impl Error {
    fn new(code: &str, message: &str) -> Self {
        Self(json!({"code":code,"message":message}))
    }
    fn usage() -> Self {
        Self::new("usage", "Invalid arguments. See tgram --help.")
    }
    fn wait(slow: bool, seconds: u64) -> Self {
        let mut e = if slow {
            Self::new(
                "slow_mode",
                "Respect the chat cooldown. No automatic retry.",
            )
        } else {
            Self::new(
                "flood_wait",
                "Telegram requested a pause. No automatic retry.",
            )
        };
        e.0["retry_after"] = json!(seconds);
        e
    }
}
impl From<io::Error> for Error {
    fn from(e: io::Error) -> Self {
        if let Some(rpc) = e
            .get_ref()
            .and_then(|inner| inner.downcast_ref::<InvocationError>())
        {
            return rpc.into();
        }
        Self::new("io_error", "Check local files and permissions.")
    }
}
// Use stable, actionable names, never the raw exception or request payload.
fn rpc_error(name: &str) -> Error {
    let (code, message) = match name {
        "PREMIUM_ACCOUNT_REQUIRED" => (
            "premium_required",
            "Telegram Premium is required for this action.",
        ),
        "REACTION_INVALID" | "REACTION_EMPTY" | "REACTION_NOT_ALLOWED" => (
            "reaction_invalid",
            "Choose a reaction allowed in this chat.",
        ),
        "REACTIONS_TOO_MANY" | "REACTIONS_TOO_MUCH" => {
            ("reaction_limit", "The reaction limit has been reached.")
        }
        "CHAT_ADMIN_REQUIRED" | "RIGHT_FORBIDDEN" | "USER_ADMIN_INVALID" => (
            "admin_required",
            "The account lacks permission for this action.",
        ),
        "CHAT_WRITE_FORBIDDEN" | "CHAT_SEND_PLAIN_FORBIDDEN" | "USER_BANNED_IN_CHANNEL" => (
            "write_forbidden",
            "This chat does not allow the account to post.",
        ),
        "CHAT_SEND_MEDIA_FORBIDDEN"
        | "CHAT_SEND_PHOTOS_FORBIDDEN"
        | "CHAT_SEND_VIDEOS_FORBIDDEN"
        | "CHAT_SEND_DOCS_FORBIDDEN"
        | "CHAT_SEND_STICKERS_FORBIDDEN"
        | "CHAT_SEND_VOICES_FORBIDDEN"
        | "CHAT_SEND_POLL_FORBIDDEN" => (
            "media_forbidden",
            "This chat does not allow that attachment type.",
        ),
        "CHANNEL_PRIVATE" | "CHAT_FORBIDDEN" => (
            "chat_inaccessible",
            "The account cannot access this conversation.",
        ),
        "USER_PRIVACY_RESTRICTED" | "USER_IS_BLOCKED" | "YOU_BLOCKED_USER" => (
            "privacy_restricted",
            "Privacy settings prevent this action.",
        ),
        "USER_NOT_PARTICIPANT" => ("not_participant", "The specified account is not a member."),
        "USERNAME_INVALID" => ("invalid_username", "Check the Telegram username."),
        "PEER_ID_INVALID" | "CHANNEL_INVALID" | "CHAT_ID_INVALID" | "USER_ID_INVALID" => (
            "peer_not_found",
            "Check the peer against the current account's chats.",
        ),
        "MESSAGE_ID_INVALID" | "MSG_ID_INVALID" => {
            ("message_not_found", "Check the chat and message ID.")
        }
        "MESSAGE_NOT_MODIFIED" => (
            "message_not_modified",
            "The requested content is already present.",
        ),
        "MESSAGE_EDIT_TIME_EXPIRED" => ("edit_expired", "The edit window has closed."),
        "MESSAGE_AUTHOR_REQUIRED" => ("not_author", "The account does not own this message."),
        "MESSAGE_DELETE_FORBIDDEN" => ("delete_forbidden", "Deletion is not permitted here."),
        "MESSAGE_TOO_LONG" | "MEDIA_CAPTION_TOO_LONG" => {
            ("message_too_long", "Shorten the message or caption.")
        }
        "FILE_REFERENCE_EXPIRED" | "FILE_REFERENCE_INVALID" => (
            "file_reference_expired",
            "Fetch the original message again to refresh the attachment reference.",
        ),
        "MEDIA_INVALID" | "PHOTO_INVALID_DIMENSIONS" | "VIDEO_FILE_INVALID" | "STICKER_INVALID" => {
            (
                "invalid_media",
                "Check the attachment format and dimensions.",
            )
        }
        "INVITE_REQUEST_SENT" => (
            "join_pending",
            "The join request was submitted. Wait for approval; do not repeat it.",
        ),
        "INVITE_HASH_INVALID"
        | "INVITE_HASH_EXPIRED"
        | "INVITE_HASH_REVOKED"
        | "INVITE_HASH_EMPTY" => ("invite_invalid", "This invite link is invalid or expired."),
        "USER_ALREADY_PARTICIPANT" => ("already_member", "The account is already in this chat."),
        "CHANNELS_TOO_MUCH" | "CHATS_TOO_MUCH" => (
            "too_many_chats",
            "Leave some chats or channels before joining more.",
        ),
        "USERS_TOO_FEW" => (
            "too_few_users",
            "Add at least one --user to create a group.",
        ),
        "USERS_TOO_MUCH" => ("too_many_users", "Add fewer users to the group."),
        "CHAT_TITLE_EMPTY" => ("invalid_title", "Use a nonempty chat title."),
        "PHONE_NUMBER_INVALID" => ("phone_invalid", "Check the phone number and country code."),
        "PHONE_CODE_EXPIRED" => (
            "code_expired",
            "Start a new interactive login; the code expired.",
        ),
        _ => ("telegram_error", "Telegram request failed."),
    };
    Error::new(code, message)
}
impl From<&InvocationError> for Error {
    fn from(e: &InvocationError) -> Self {
        match e {
            InvocationError::Rpc(r) if r.name.starts_with("SLOWMODE_WAIT") => {
                Self::wait(true, u64::from(r.value.unwrap_or(1)))
            }
            InvocationError::Rpc(r) if r.code == 420 || r.name.starts_with("FLOOD_WAIT") => {
                Self::wait(false, u64::from(r.value.unwrap_or(60)))
            }
            InvocationError::Rpc(r) if r.code == 401 => {
                Self::new("login_required", "Run tgram login locally.")
            }
            InvocationError::Rpc(r) if r.name == "USERNAME_NOT_OCCUPIED" => {
                Self::new("peer_not_found", "Unknown username.")
            }
            InvocationError::Rpc(r) => rpc_error(&r.name),
            InvocationError::Io(_) | InvocationError::Dropped(_) => {
                Self::new("disconnected", "Connection lost.")
            }
            _ => Self::new("telegram_error", "Telegram request failed."),
        }
    }
}
#[test]
fn telegram_errors_are_specific_and_never_echo_request_data() {
    for (name, code) in [
        ("PREMIUM_ACCOUNT_REQUIRED", "premium_required"),
        ("CHAT_ADMIN_REQUIRED", "admin_required"),
        ("REACTION_INVALID", "reaction_invalid"),
        ("MESSAGE_NOT_MODIFIED", "message_not_modified"),
        ("CHAT_WRITE_FORBIDDEN", "write_forbidden"),
        ("UNKNOWN_SECRET", "telegram_error"),
    ] {
        let err = rpc_error(name);
        assert_eq!(err.0["code"], code);
        assert!(!err.0.to_string().contains(name));
    }
}
impl From<InvocationError> for Error {
    fn from(e: InvocationError) -> Self {
        (&e).into()
    }
}
impl From<SignInError> for Error {
    fn from(e: SignInError) -> Self {
        match e {
            SignInError::Other(e) => e.into(),
            _ => Self::new(
                "login_required",
                "Sign-in failed. Check the account and try again locally.",
            ),
        }
    }
}

async fn identify(
    c: &Client,
    cfg: &Config,
    a: &Request<'_>,
    session: &AppSession,
    updates: &mut watch::Updates,
) -> Result<Peer> {
    // GetUsers(self) already authenticates the session. Only interactive
    // sign-in needs a separate probe before requesting a code or a QR.
    let user = if a.name != "login" || c.is_authorized().await? {
        c.get_me().await?
    } else if a.flag("qr") {
        qr::login(c, cfg, session, updates).await?
    } else if a.name == "login" {
        let phone = match &cfg.phone {
            Some(p) => p.clone(),
            None => rpassword::prompt_password("Phone with country code: ")?,
        };
        let token = c.request_login_code(&phone, &cfg.hash).await?;
        let code = rpassword::prompt_password("Telegram code: ")?;
        match c.sign_in(&token, code.trim()).await {
            Err(SignInError::PasswordRequired(t)) => {
                c.check_password(t, rpassword::prompt_password("Two-step password: ")?)
                    .await?
            }
            result => result?,
        }
    } else {
        return Err(Error::new("login_required", "Run tgram login locally."));
    };
    if let Some(expected) = &cfg.phone {
        let digits = |p: &str| p.chars().filter(char::is_ascii_digit).collect::<String>();
        if user.phone().map(digits) != Some(digits(expected)) {
            return Err(Error::new(
                "wrong_account",
                "The profile and account do not match.",
            ));
        }
    }
    Ok(Peer::User(user))
}

struct Account<'a> {
    c: Client,
    me: Peer,
    cfg: &'a Config,
    session: &'a AppSession,
}
impl Account<'_> {
    fn id(&self) -> i64 {
        self.me.id().bot_api_dialog_id_unchecked()
    }
    async fn execute(
        &self,
        a: &Request<'_>,
        out: &mut Value,
        updates: watch::Updates,
    ) -> Result<Value> {
        match a.name {
            "login" => return Ok(json!({"authorized":true,"account_id":self.id()})),
            "whoami" => return Ok(json!({"account":peer::Info::new(&self.me)})),
            "logout" => {
                self.c.sign_out().await?;
                return Ok(json!({"authorized":false}));
            }
            "chats" | "unread" => return self.chats(a).await,
            "contacts" => return self.people(a, None).await,
            "sync" | "daemon" => return self.sync(a, out).await,
            "ui" => return self.ui(a, out).await,
            "stickers" => return self.stickers(a).await,
            "folders" | "folder-create" | "folder-delete" => {
                return self.folders(a, out, None).await;
            }
            "find" | "top" | "timeline" if a.flag("sync") => {
                return self.synced_local(a).await;
            }
            _ => {}
        }
        if matches!(a.name, "create-group" | "create-channel") {
            return self.create_chat(a, out).await;
        }
        if a.name == "join" && a.invite.is_some() {
            return self.invite_join(a, out).await;
        }
        let Some(s) = &a.peer else {
            out["chat"] = Value::Null;
            return self.history(a, None).await;
        };
        if a.name == "watch" {
            self.cfg.wait_flood().await?;
        }
        let chat = peer::resolve(&self.c, &self.me, s, &self.cfg.policy, a.writes()).await?;
        out["chat"] = json!(&chat.info);
        match a.name {
            "read" | "search" => self.history(a, Some(&chat)).await,
            "watch" => self.watch(a, &chat, updates).await,
            "scheduled" | "cancel" | "reschedule" => self.queue_command(a, &chat, out).await,
            "send" | "reply" | "upload" | "voice" | "poll" | "sticker" => {
                self.post(a, &chat, out).await
            }
            "folder-add" | "folder-remove" => self.folders(a, out, Some(&chat)).await,
            "invite" => self.invite(a, &chat, out).await,
            "archive" | "unarchive" | "join" | "leave" | "delete-chat" | "mute" | "unmute"
            | "ban" | "unban" | "kick" | "promote" | "demote" => self.manage(a, &chat, out).await,
            "message" => self.message(a, &chat).await,
            "members" => self.people(a, Some(&chat)).await,
            "thread" | "comments" | "topics" => self.discussion(a, &chat).await,
            "download" => self.download(a, &chat).await,
            _ if cli::is_write(a.name) => self.change(a, &chat, out).await,
            _ => Err(Error::usage()),
        }
    }
}

async fn run(
    root: &clap::ArgMatches,
    profile: &clap::ArgMatches,
    out: &mut Value,
) -> Result<Value> {
    let cfg = Config::load(profile)?;
    let a = Request::parse(root, &cfg)?;
    let syncing_local = matches!(a.name, "find" | "top" | "timeline") && a.flag("sync");
    if matches!(a.name, "find" | "export" | "top" | "timeline" | "prune") && !syncing_local {
        return archive::local(&cfg, &a).await;
    }
    Box::pin(connected(a, &cfg, out)).await
}
async fn connected(a: Request<'_>, cfg: &Config, out: &mut Value) -> Result<Value> {
    let _watch = if a.name == "watch" {
        Some(cfg.watch_lock()?)
    } else {
        if matches!(a.name, "login" | "logout") {
            cfg.refuse_watching(a.name)?;
        }
        None
    };
    if a.writes() && !matches!(a.name, "login" | "logout") {
        out["sent"] = json!([]);
        out["delivery"] = json!("not_started");
    }
    if a.schedule.is_some() || matches!(a.name, "cancel" | "scheduled") {
        out["scheduled"] = json!(true);
        if let Some(t) = a.schedule {
            out["scheduled_at"] = json!(
                jiff::Timestamp::from_second(
                    jiff::Timestamp::try_from(t)
                        .map_err(|_| Error::usage())?
                        .as_second()
                )
                .map_err(|_| Error::usage())?
                .to_string()
            );
        }
        if matches!(a.name, "cancel" | "reschedule") {
            out["scheduled_id"] = json!(format!("scheduled:{}", a.id.unwrap()));
        }
    }
    if a.flag("dry-run") {
        return Ok(a.preview());
    }
    if a.name == "ui" && !(io::stdin().is_terminal() && io::stderr().is_terminal()) {
        return Err(Error::new(
            "terminal_required",
            "Run tgram ui in a terminal.",
        ));
    }
    let login = a.name == "login";
    if login && !(io::stdin().is_terminal() && io::stderr().is_terminal()) {
        return Err(Error::new(
            "terminal_required",
            "Run tgram login at a private terminal.",
        ));
    }
    let pause = config::ReadPause::new(&a, cfg);
    let allow_wait = !matches!(a.name, "login" | "logout") && !a.flag("no-wait");
    let mut lock_waited = std::time::Duration::ZERO;
    let report_wait = |out: &mut Value, waited: std::time::Duration| {
        if waited > std::time::Duration::from_secs(1) {
            out["lock_waited_seconds"] = json!(waited.as_secs_f64());
        }
    };
    let lock = loop {
        let started = std::time::Instant::now();
        let attempt = cfg.lock_waiting(login, allow_wait);
        lock_waited += started.elapsed();
        match attempt {
            Ok(locks) => break locks,
            Err(e) if e.0["code"] == "flood_wait" => {
                let Some(delay) = pause.claim(e.0["retry_after"].as_u64().unwrap_or_default())
                else {
                    report_wait(out, lock_waited);
                    return Err(e);
                };
                tokio::time::sleep(delay).await;
                out["waited_seconds"] = json!(delay.as_secs());
            }
            Err(e) => {
                report_wait(out, lock_waited);
                return Err(e);
            }
        }
    };
    report_wait(out, lock_waited);
    let session = SqliteSession::open(&cfg.session)
        .await
        .map_err(|_| Error::new("unsafe_session", "Cannot open this profile session."))?;
    let params = ConnectionParams {
        retry_policy: Box::new(pause.clone()),
        ..Default::default()
    };
    let session = Arc::new(AppSession::new(session));
    let SenderPool {
        runner,
        handle,
        mut updates,
    } = SenderPool::with_configuration(session.clone(), cfg.api_id, params);
    let c = Client::new(handle);
    let worker = tokio::spawn(runner.run());
    let startup = tokio::select! {
        r=identify(&c,cfg,&a,&session,&mut updates)=>r,
        _=tokio::signal::ctrl_c()=>Err(Error::new("interrupted","Interrupted.")),
    };
    let result = match startup {
        Ok(me) => {
            let overlay = if a.name == "watch" {
                session
                    .start_overlay()
                    .await
                    .map_err(|_| Error::new("unsafe_session", "Cannot read this profile session."))
            } else {
                Ok(())
            };
            match overlay {
                Ok(()) => {
                    if a.name == "watch" {
                        drop(lock);
                    }
                    let account = Account {
                        c: c.clone(),
                        me,
                        cfg,
                        session: &session,
                    };
                    tokio::select! {
                        r=account.execute(&a,out,updates)=>r,
                        _=tokio::signal::ctrl_c()=>Err(Error::new("interrupted","Interrupted.")),
                    }
                }
                Err(error) => Err(error),
            }
        }
        Err(error) => Err(error),
    };
    if pause.seconds() > 0 {
        out["waited_seconds"] = json!(pause.seconds());
    }
    if let Err(ref error) = result {
        cfg.save_wait(error, out["chat"]["id"].as_i64())?;
    }
    c.disconnect();
    let _ = worker.await;
    result
}
fn emit(v: &Value) -> Result<()> {
    writeln!(io::stdout().lock(), "{v}")?;
    io::stdout().flush()?;
    Ok(())
}
fn finish(mut out: Value, r: Result<Value>) -> Value {
    match r {
        Ok(Value::Object(fields)) => {
            out.as_object_mut().unwrap().extend(fields);
            out["ok"] = json!(true);
        }
        Ok(_) => unreachable!(),
        Err(e) => out["error"] = e.0,
    }
    out
}
fn main() -> ExitCode {
    // Do not expose payloads in library panics, or imply that a send is safe to retry.
    std::panic::set_hook(Box::new(|_| {}));
    if std::env::args_os().skip(1).eq(["--version"]) {
        println!("tgram {}", env!("CARGO_PKG_VERSION"));
        return ExitCode::SUCCESS;
    }
    std::panic::catch_unwind(start).unwrap_or_else(|_|{
        let _=emit(&json!({"ok":false,"delivery":"unknown","error":{"code":"internal_error","message":"Inspect the chat before retrying."}}));
        ExitCode::FAILURE
    })
}
// Each cycle runs the same read-only path as a one-shot sync and drops
// both locks and the client before sleeping. Never loop on an RPC refusal.
async fn daemon(root: &clap::ArgMatches, options: &clap::ArgMatches) -> ExitCode {
    let interval = std::time::Duration::from_secs(*options.get_one::<u64>("interval").unwrap());
    let mut left = options
        .get_one::<u64>("cycles")
        .copied()
        .unwrap_or(u64::MAX);
    loop {
        let mut out = json!({"ok":false});
        let result = run(root, root, &mut out).await;
        let mut event = finish(out, result);
        output::project(&mut event, root);
        if emit(&event).is_err() {
            return ExitCode::FAILURE;
        }
        if event["ok"] == true {
            left -= 1;
            if left == 0 {
                return ExitCode::SUCCESS;
            }
        } else if event["error"]["code"] != "busy" && event["error"]["code"] != "disconnected" {
            return ExitCode::FAILURE;
        }
        tokio::select! {
            _=tokio::signal::ctrl_c()=>return ExitCode::SUCCESS,
            _=tokio::time::sleep(interval)=>{}
        }
    }
}
#[tokio::main(flavor = "current_thread")]
async fn start() -> ExitCode {
    let mut out = json!({"ok":false});
    let result = match cli::entry().try_get_matches() {
        Ok(root) => {
            if root.get_flag("yaml")
                && matches!(
                    root.subcommand_name(),
                    Some("daemon" | "watch" | "mcp" | "completions")
                )
            {
                let _ = emit(&finish(out, Err(Error::usage())));
                return ExitCode::FAILURE;
            }
            if let Some(("daemon", cmd)) = root.subcommand() {
                return daemon(&root, cmd).await;
            }
            if let Some(("completions", cmd)) = root.subcommand() {
                clap_complete::generate(
                    *cmd.get_one::<clap_complete::Shell>("SHELL").unwrap(),
                    &mut cli::cli(),
                    "tgram",
                    &mut io::stdout(),
                );
                return ExitCode::SUCCESS;
            }
            if root.subcommand_name() == Some("mcp") {
                return mcp::serve(&root).await;
            }
            let r = run(&root, &root, &mut out).await;
            let mut response = finish(out, r);
            output::project(&mut response, &root);
            let json = root.get_flag("json")
                || root.subcommand_name() == Some("watch")
                || !io::stdout().is_terminal();
            let written = if root.get_flag("yaml") {
                output::yaml(&response)
            } else {
                output::display(&response, json)
            };
            return if written.is_ok() && response["ok"] == true {
                ExitCode::SUCCESS
            } else {
                ExitCode::FAILURE
            };
        }
        Err(e) if !e.use_stderr() => {
            let _ = e.print();
            return ExitCode::SUCCESS;
        }
        Err(e) => Err(cli::usage_error(&e)),
    };
    let response = finish(out, result);
    if emit(&response).is_ok() && response["ok"] == true {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}
