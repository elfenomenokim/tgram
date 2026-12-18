use crate::{Error, Result, peer::Policy};
use clap::ArgMatches;
use serde::Deserialize;
use std::{
    env,
    fs::{self, File, OpenOptions},
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicU32, Ordering},
    },
    time::{Duration, SystemTime},
};

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct Settings {
    api_id: Option<i32>,
    api_hash: Option<String>,
    phone: Option<String>,
    session: Option<PathBuf>,
    state: Option<PathBuf>,
    env_file: Option<PathBuf>,
    read_only: bool,
    block: Vec<String>,
    allow: Vec<String>,
    block_write: Vec<String>,
}
#[cfg_attr(test, derive(Default))]
pub struct Config {
    pub session: PathBuf,
    pub state: PathBuf,
    pub api_id: i32,
    pub hash: String,
    pub phone: Option<String>,
    pub read_only: bool,
    pub flood_wait: u32,
    pub policy: Policy,
}
fn var(k: &str) -> Option<String> {
    env::var(k).ok().filter(|v| !v.is_empty())
}
fn bad() -> Error {
    Error::new(
        "config_missing",
        "Check the profile file and TG_API_ID / TG_API_HASH.",
    )
}
impl Config {
    pub fn load(m: &ArgMatches) -> Result<Self> {
        let profile = m
            .get_one::<String>("profile")
            .cloned()
            .or_else(|| var("TGRAM_PROFILE"))
            .unwrap_or_else(|| "default".into());
        if profile.is_empty()
            || !profile
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b"-_".contains(&c))
        {
            return Err(Error::usage());
        }
        let home = env::home_dir().ok_or_else(bad)?;
        let expand = |p: PathBuf| match p.strip_prefix("~") {
            Ok(end) => home.join(end),
            Err(_) => p,
        };
        let root = home.join(".config/tgram").join(profile);
        let explicit = m
            .get_one::<String>("config")
            .cloned()
            .or_else(|| var("TGRAM_CONFIG"));
        let path = explicit
            .as_ref()
            .map(|s| expand(s.into()))
            .unwrap_or_else(|| root.join("config.toml"));
        let s: Settings = match fs::read_to_string(path) {
            Ok(v) => toml::from_str(&v).map_err(|_| bad())?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound && explicit.is_none() => {
                Settings::default()
            }
            Err(_) => return Err(bad()),
        };
        let file = s
            .env_file
            .map(|p| fs::read_to_string(expand(p)))
            .transpose()
            .map_err(|_| bad())?
            .unwrap_or_default();
        let param = |k: &str| {
            var(k).or_else(|| {
                file.lines()
                    .rev()
                    .filter_map(|line| line.trim().split_once('='))
                    .find(|(key, _)| key.trim() == k)
                    .map(|(_, v)| v.trim().trim_matches(['\'', '"']).to_owned())
            })
        };
        let list = |k: &str, mut vs: Vec<String>| {
            if let Some(value) = var(k) {
                vs.extend(value.split(',').map(str::trim).map(str::to_owned));
            }
            vs
        };
        let read_only = match var("TGRAM_READ_ONLY").as_deref() {
            Some("true" | "1") => true,
            None | Some("false" | "0") => s.read_only,
            _ => return Err(bad()),
        };
        let state = var("TGRAM_STATE")
            .map(PathBuf::from)
            .or(s.state)
            .map(expand)
            .unwrap_or(root.join("state"));
        Ok(Self {
            session: var("TGRAM_SESSION")
                .map(PathBuf::from)
                .or(s.session)
                .map(expand)
                .unwrap_or(root.join("account.session")),
            state,
            api_id: param("TG_API_ID")
                .map(|s| s.parse())
                .transpose()
                .map_err(|_| bad())?
                .or(s.api_id)
                .unwrap_or(0),
            hash: param("TG_API_HASH").or(s.api_hash).unwrap_or_default(),
            phone: param("TG_PHONE").or(s.phone),
            read_only,
            flood_wait: *m.get_one::<u32>("flood-wait").unwrap(),
            policy: Policy {
                block: list("TGRAM_BLOCK", s.block),
                allow: list("TGRAM_ALLOW", s.allow),
                block_write: list("TGRAM_BLOCK_WRITE", s.block_write),
            },
        })
    }

    fn try_lock(&self, login: bool) -> Result<(File, File)> {
        if !login && !self.session.try_exists()? {
            return Err(Error::new(
                "session_missing",
                "Run tgram login in your own terminal.",
            ));
        }
        if self.api_id <= 0 || self.hash.is_empty() {
            return Err(bad());
        }
        directory(&self.state)?;
        let lock = private(&self.state.join("session.lock"), true)?;
        lock.try_lock().map_err(|_| busy())?;
        let wait = remaining(&self.state.join("flood"))?;
        if !wait.is_zero() {
            return Err(Error::wait(false, wait.as_secs() + 1));
        }
        if let Some(parent) = self.session.parent() {
            directory(parent)?;
        }
        // Windows file locks deny SQLite reads, so coordinate by sidecar.
        let session = private(&self.session.with_added_extension("lock"), true)?;
        session.try_lock().map_err(|_| busy())?;
        private(&self.session, login)?;
        Ok((lock, session))
    }
    #[cfg(test)]
    pub fn lock(&self, login: bool) -> Result<(File, File)> {
        self.try_lock(login)
    }
    pub fn lock_waiting(&self, login: bool, wait: bool) -> Result<(File, File)> {
        let started = std::time::Instant::now();
        loop {
            match self.try_lock(login) {
                Ok(locks) => return Ok(locks),
                Err(e) if wait && e.0["code"] == "busy" => {
                    let left = LOCK_WAIT.saturating_sub(started.elapsed());
                    if left.is_zero() {
                        return Err(e);
                    }
                    std::thread::sleep(LOCK_POLL.min(left));
                }
                Err(e) => return Err(e),
            }
        }
    }
    pub fn save_wait(&self, error: &Error, chat: Option<i64>) -> Result<()> {
        let Some(secs) = error.0["retry_after"].as_u64() else {
            return Ok(());
        };
        let name = if error.0["code"] == "slow_mode" {
            chat.map(|x| x.to_string()).unwrap_or("flood".into())
        } else {
            "flood".into()
        };
        defer(&self.state.join(name), Duration::from_secs(secs))
    }
    pub fn watch_lock(&self) -> Result<WatchLock> {
        directory(&self.state)?;
        let mut file = private(&self.state.join("watch.lock"), true)?;
        match file.try_lock() {
            Ok(()) => {
                use std::io::{Seek, SeekFrom, Write};
                file.set_len(0)?;
                file.seek(SeekFrom::Start(0))?;
                write!(file, "{}", std::process::id())?;
                file.flush()?;
                // Windows locks are mandatory, so others read the PID from an unlocked copy.
                std::fs::write(self.state.join("watch.pid"), std::process::id().to_string())?;
                Ok(WatchLock(file))
            }
            Err(_) => {
                let who = self
                    .watcher_pid(&mut file)
                    .map(|pid| format!(" (PID {pid})"))
                    .unwrap_or_default();
                Err(Error::new(
                    "busy",
                    &format!(
                        "Another watcher{who} is already running for this profile. Stop it first."
                    ),
                ))
            }
        }
    }
    pub fn refuse_watching(&self, action: &str) -> Result<()> {
        let path = self.state.join("watch.lock");
        if !path.try_exists()? {
            return Ok(());
        }
        let mut file = private(&path, false)?;
        if file.try_lock().is_err() {
            let who = self
                .watcher_pid(&mut file)
                .map(|pid| format!(" (PID {pid})"))
                .unwrap_or_default();
            return Err(Error::new(
                "busy",
                &format!(
                    "Stop the watcher first{who}; it is still running, so {action} cannot start."
                ),
            ));
        }
        Ok(())
    }
    fn watcher_pid(&self, lock: &mut File) -> Option<String> {
        private(&self.state.join("watch.pid"), false)
            .ok()
            .and_then(|mut file| read_pid(&mut file))
            .or_else(|| read_pid(lock))
    }
    pub async fn wait_flood(&self) -> Result<()> {
        wait_flood_path(&self.state.join("flood")).await
    }
    pub fn watcher_running(&self) -> bool {
        let Ok(file) = private(&self.state.join("watch.lock"), false) else {
            return false;
        };
        file.try_lock().is_err()
    }
    pub fn poke_watcher(&self) -> Result<()> {
        if !self.watcher_running() {
            return Ok(());
        }
        let file = private(&self.state.join("watch.poke"), true)?;
        let now = SystemTime::now();
        let stamp = match file.metadata()?.modified() {
            Ok(old) if now <= old => old + Duration::from_nanos(1),
            _ => now,
        };
        file.set_modified(stamp)?;
        Ok(())
    }
    pub fn poke_stamp(&self) -> Option<SystemTime> {
        fs::metadata(self.state.join("watch.poke"))
            .ok()?
            .modified()
            .ok()
    }
    pub fn poke_changed(&self, last: &mut Option<SystemTime>) -> bool {
        let now = self.poke_stamp();
        if now == *last {
            false
        } else {
            *last = now;
            true
        }
    }
}
pub async fn wait_flood_path(path: &Path) -> Result<()> {
    loop {
        let wait = remaining(path)?;
        if wait.is_zero() {
            return Ok(());
        }
        tokio::time::sleep(wait).await;
    }
}
const LOCK_WAIT: Duration = Duration::from_secs(10);
const LOCK_POLL: Duration = Duration::from_millis(75);
pub struct WatchLock(File);
impl Drop for WatchLock {
    fn drop(&mut self) {
        use std::io::{Seek, SeekFrom};
        let _ = self.0.set_len(0);
        let _ = self.0.seek(SeekFrom::Start(0));
    }
}
fn read_pid(file: &mut File) -> Option<String> {
    use std::io::{Read, Seek, SeekFrom};
    file.seek(SeekFrom::Start(0)).ok()?;
    let mut buf = [0u8; 32];
    let n = file.read(&mut buf).ok()?;
    let text = std::str::from_utf8(&buf[..n]).ok()?.trim();
    (!text.is_empty() && text.len() <= 20 && text.bytes().all(|b| b.is_ascii_digit()))
        .then(|| text.to_owned())
}

// One budget across identification, parallel requests, and a cooldown left
// by a previous command. Retry the single rejected RPC, never replay a command.
#[derive(Clone)]
pub struct ReadPause {
    threshold: u32,
    seconds: Arc<AtomicU32>,
    flood: PathBuf,
}
impl ReadPause {
    pub fn new(a: &crate::Request<'_>, cfg: &Config) -> Self {
        let allowed = !a.writes() && a.name != "ui" && a.opt("keep").is_none();
        Self {
            threshold: if allowed { cfg.flood_wait } else { 0 },
            seconds: Arc::default(),
            flood: cfg.state.join("flood"),
        }
    }
    pub fn seconds(&self) -> u32 {
        self.seconds.load(Ordering::Relaxed)
    }
    pub fn claim(&self, seconds: u64) -> Option<Duration> {
        if seconds == 0 || seconds > u64::from(self.threshold) {
            return None;
        }
        self.seconds
            .compare_exchange(
                0,
                u32::try_from(seconds).ok()?,
                Ordering::Relaxed,
                Ordering::Relaxed,
            )
            .ok()?;
        Some(Duration::from_secs(seconds))
    }
}
impl grammers_client::sender::RetryPolicy for ReadPause {
    fn should_retry(
        &self,
        ctx: &grammers_client::sender::RetryContext,
    ) -> std::ops::ControlFlow<(), Duration> {
        use std::ops::ControlFlow::*;
        if ctx.fail_count.get() == 1
            && let grammers_client::InvocationError::Rpc(rpc) = &ctx.error
            && rpc.code == 420
            && rpc.name == "FLOOD_WAIT"
            && let Some(delay) = rpc.value.and_then(|s| self.claim(u64::from(s)))
        {
            // Keep the cooldown even if the process is interrupted during sleep.
            if defer(&self.flood, delay).is_ok() {
                return Continue(delay);
            }
            self.seconds.store(0, Ordering::Relaxed);
        }
        Break(())
    }
}
#[test]
fn short_wait_is_one_read_rpc_only() {
    use grammers_client::sender::{RetryContext, RetryPolicy, RpcError};
    let tmp = tempfile::tempdir().unwrap();
    let policy = |args: &[&str], threshold| {
        let cfg = Config {
            state: tmp.path().to_owned(),
            flood_wait: threshold,
            ..Default::default()
        };
        let root = crate::cli::cli().try_get_matches_from(args).unwrap();
        ReadPause::new(&crate::Request::parse(&root, &cfg).unwrap(), &cfg)
    };
    let ctx = |name: &str, n| RetryContext {
        fail_count: std::num::NonZeroU32::MIN,
        slept_so_far: Duration::ZERO,
        error: grammers_client::InvocationError::Rpc(RpcError {
            code: 420,
            name: name.into(),
            value: Some(n),
            caused_by: None,
        }),
    };
    let read = ["tgram", "scheduled", "me"];
    let pause = policy(&read, 5);
    assert!(pause.should_retry(&ctx("FLOOD_WAIT", 6)).is_break());
    assert!(pause.should_retry(&ctx("SLOWMODE_WAIT", 1)).is_break());
    assert_eq!(
        pause.should_retry(&ctx("FLOOD_WAIT", 5)),
        std::ops::ControlFlow::Continue(Duration::from_secs(5))
    );
    assert!(pause.clone().should_retry(&ctx("FLOOD_WAIT", 1)).is_break());
    assert_eq!(pause.seconds(), 5);
    for denied in [
        policy(&read, 0),
        policy(&["tgram", "send", "me", "fixture"], 5),
        policy(&["tgram", "cancel", "me", "scheduled:7", "--yes"], 5),
        policy(&["tgram", "ui"], 5),
    ] {
        assert!(denied.should_retry(&ctx("FLOOD_WAIT", 1)).is_break());
    }
    assert!(
        policy(&read, 2)
            .should_retry(&ctx("FLOOD_WAIT", 3))
            .is_break()
    );
}
#[test]
fn watch_lock_blocks_second_watcher_and_login_or_logout() {
    let tmp = tempfile::tempdir().unwrap();
    let session = tmp.path().join("account.session");
    private(&session, true).unwrap();
    let cfg = Config {
        state: tmp.path().join("state"),
        session,
        api_id: 1,
        hash: "fixture".into(),
        ..Default::default()
    };
    let held = cfg.watch_lock().unwrap();
    let command_locks = cfg.lock(false).unwrap();
    drop(command_locks);
    let err = cfg.watch_lock().err().unwrap();
    assert_eq!(err.0["code"], "busy");
    let message = err.0["message"].as_str().unwrap();
    assert!(message.contains("watcher"), "{message}");
    assert!(
        message.contains(&std::process::id().to_string()),
        "{message}"
    );
    for action in ["login", "logout"] {
        let err = cfg.refuse_watching(action).unwrap_err();
        assert_eq!(err.0["code"], "busy");
        assert!(
            err.0["message"]
                .as_str()
                .unwrap()
                .contains("Stop the watcher first")
        );
    }
    drop(held);
    assert!(cfg.refuse_watching("logout").is_ok());
    let released = cfg.watch_lock().unwrap();
    drop(released);
}
#[test]
fn lock_waits_for_session_locks_unless_no_wait() {
    let tmp = tempfile::tempdir().unwrap();
    let session = tmp.path().join("account.session");
    private(&session, true).unwrap();
    let cfg = Config {
        state: tmp.path().join("state"),
        session: session.clone(),
        api_id: 1,
        hash: "fixture".into(),
        ..Default::default()
    };
    let held = cfg.lock(false).unwrap();
    let started = std::time::Instant::now();
    let err = cfg.lock_waiting(false, false).unwrap_err();
    assert_eq!(err.0["code"], "busy");
    assert!(started.elapsed() < Duration::from_millis(500));

    let other = Config {
        state: tmp.path().join("state"),
        session,
        api_id: 1,
        hash: "fixture".into(),
        ..Default::default()
    };
    let waiter = std::thread::spawn(move || {
        let started = std::time::Instant::now();
        let locks = other.lock_waiting(false, true).unwrap();
        let elapsed = started.elapsed();
        drop(locks);
        elapsed
    });
    std::thread::sleep(Duration::from_millis(140));
    drop(held);
    let waited = waiter.join().unwrap();
    assert!(waited >= Duration::from_millis(100), "{waited:?}");
}
#[test]
fn poke_is_touched_only_while_a_watcher_lock_is_held() {
    let tmp = tempfile::tempdir().unwrap();
    let cfg = Config {
        state: tmp.path().into(),
        ..Default::default()
    };
    let poke = cfg.state.join("watch.poke");
    let mut last = cfg.poke_stamp();
    assert!(last.is_none());
    cfg.poke_watcher().unwrap();
    assert!(!poke.try_exists().unwrap());

    let held = cfg.watch_lock().unwrap();
    cfg.poke_watcher().unwrap();
    assert!(poke.try_exists().unwrap());
    assert!(cfg.poke_changed(&mut last));
    assert!(!cfg.poke_changed(&mut last));
    cfg.poke_watcher().unwrap();
    assert!(cfg.poke_changed(&mut last));

    drop(held);
    let before = cfg.poke_stamp();
    cfg.poke_watcher().unwrap();
    assert_eq!(cfg.poke_stamp(), before);
}
#[tokio::test]
async fn wait_flood_respects_another_writers_marker() {
    let tmp = tempfile::tempdir().unwrap();
    let cfg = Config {
        state: tmp.path().into(),
        ..Default::default()
    };
    directory(&cfg.state).unwrap();
    defer(&cfg.state.join("flood"), Duration::from_millis(80)).unwrap();
    let started = std::time::Instant::now();
    cfg.wait_flood().await.unwrap();
    assert!(started.elapsed() >= Duration::from_millis(60));
}
fn busy() -> Error {
    Error::new("busy", "Another command holds this session. Let it finish.")
}
fn directory(p: &Path) -> Result<()> {
    let mut options = fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        options.mode(0o700);
    }
    options.recursive(true).create(p)?;
    Ok(())
}
pub fn private(p: &Path, create: bool) -> Result<File> {
    let reject = || Error::new("unsafe_session", "Use a private regular file, not a link.");
    if let Ok(m) = fs::symlink_metadata(p) {
        if !m.is_file() {
            return Err(reject());
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            if m.nlink() != 1 || m.mode() & 0o077 != 0 {
                return Err(reject());
            }
        }
    }
    let mut opts = OpenOptions::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    Ok(opts.read(true).write(true).create(create).open(p)?)
}
fn remaining(p: &Path) -> Result<Duration> {
    match p.symlink_metadata() {
        Ok(m) if m.is_file() => Ok(m
            .modified()?
            .duration_since(SystemTime::now())
            .unwrap_or_default()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Duration::ZERO),
        _ => Err(Error::new("state_error", "Cannot check the cooldown.")),
    }
}
pub fn defer(p: &Path, d: Duration) -> Result<()> {
    private(p, true)?.set_modified(SystemTime::now() + d)?;
    Ok(())
}
pub const PAUSE: Duration = Duration::from_millis(1500);
pub async fn pace(p: &Path) -> Result<()> {
    let wait = remaining(p)?;
    if wait > Duration::from_millis(1600) {
        return Err(Error::wait(true, wait.as_secs() + 1));
    }
    tokio::time::sleep(wait).await;
    defer(p, PAUSE)
}
