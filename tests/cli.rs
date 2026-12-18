#![forbid(unsafe_code)]
use serde_json::Value;
use std::process::{Command, Stdio};
fn run(args: &[&str]) -> (std::process::Output, tempfile::TempDir) {
    let root = tempfile::tempdir().unwrap();
    let config = root.path().join("config.toml");
    std::fs::write(&config, "block_write=['@Example']\n").unwrap();
    let result = Command::new(env!("CARGO_BIN_EXE_tgram"))
        .env_clear()
        .env("HOME", root.path())
        .env("USERPROFILE", root.path())
        .env("TGRAM_CONFIG", config)
        .args(args)
        .stdin(Stdio::null())
        .output()
        .unwrap();
    (result, root)
}
fn invoke(args: &[&str]) -> Value {
    let (result, root) = run(args);
    assert!(result.stderr.is_empty());
    let v: Value = serde_json::from_slice(&result.stdout).unwrap();
    assert_eq!(v["ok"], result.status.success());
    assert_eq!(root.path().read_dir().unwrap().count(), 1);
    v
}
#[test]
fn no_connection() {
    for (args, code) in [
        (vec!["login"], "terminal_required"),
        (vec!["login", "--qr"], "terminal_required"),
        (vec!["ui"], "terminal_required"),
        (
            vec!["scheduled", "me", "--flood-wait", "0"],
            "session_missing",
        ),
        (vec!["scheduled", "me", "--flood-wait", "6"], "usage"),
        (vec!["delete", "me", "scheduled:7", "--yes"], "scheduled_id"),
        (vec!["cancel", "me", "scheduled:0", "--yes"], "usage"),
        (vec!["reschedule", "me", "7", "--yes"], "usage"),
        (
            vec!["daemon", "--unread", "--cycles", "1"],
            "session_missing",
        ),
        (vec!["daemon", "me", "--interval", "3"], "usage"),
        (vec!["sync", "me", "--parallel", "5"], "usage"),
        (vec!["sync", "me", "--keep", "10"], "confirmation_required"),
        (vec!["prune", "--keep", "1"], "confirmation_required"),
        (
            vec!["prune", "--keep", "1", "--yes", "--read-only"],
            "read_only",
        ),
        (vec!["find", "[", "--regex"], "invalid_regex"),
        (vec!["stickers", "--emoji", "🌙"], "session_missing"),
        (vec!["stickers", "--pack", "Synthetic"], "session_missing"),
        (vec!["folders"], "session_missing"),
        (vec!["folder-delete", "1", "--yes"], "usage"),
        (vec!["promote", "-42", "me", "--dry-run"], "usage"),
        (vec!["ban", "-42", "@Example", "--dry-run"], "blocked_peer"),
        (vec!["read", "me", "--scan-limit", "10001"], "usage"),
        (vec!["search", "x", "--scan-limit", "0"], "usage"),
        (vec!["sync", "--unread", "me"], "usage"),
        (vec!["sync", "me", "--backfill", "--refresh"], "usage"),
        (vec!["sync", "me", "-42", "--backfill"], "session_missing"),
        (vec!["logout"], "confirmation_required"),
        (vec!["--read-only", "logout", "--yes"], "read_only"),
        (vec!["send", "@EXAMPLE", "hi", "--dry-run"], "blocked_peer"),
        (vec!["read", "-42", "--limit", "101"], "usage"),
        (vec!["send", "me", "   ", "--dry-run"], "invalid_lines"),
        (
            vec!["reply", "--chat", "me", "0", "test", "--dry-run"],
            "usage",
        ),
        (vec!["upload", "me", "missing", "--dry-run"], "invalid_file"),
    ] {
        assert_eq!(invoke(&args)["error"]["code"], code, "{args:?}");
    }
}
#[test]
fn protected_writes() {
    for args in [
        vec!["archive", "-42"],
        vec!["unarchive", "-42"],
        vec!["mute", "-42", "--duration", "86400"],
        vec!["unmute", "-42"],
        vec!["join", "@sample"],
        vec!["invite", "me", "--create"],
        vec!["create-group", "Example", "--user", "@sample"],
        vec!["create-channel", "Example"],
        vec!["leave", "-42"],
        vec!["ban", "-42", "@sample"],
        vec!["kick", "-42", "@sample"],
        vec!["unban", "-42", "@sample"],
        vec!["promote", "-42", "@sample"],
        vec!["demote", "-42", "@sample"],
        vec!["folder-create", "Notes", "me", "@sample"],
        vec!["folder-add", "-42", "2"],
        vec!["folder-remove", "-42", "2"],
        vec!["folder-delete", "2"],
        vec!["sticker", "me", "Synthetic", "1234"],
        vec!["delete", "me", "1"],
        vec!["cancel", "me", "scheduled:7"],
        vec![
            "reschedule",
            "me",
            "scheduled:7",
            "--schedule",
            "2037-01-01T00:00:00Z",
        ],
        vec!["mark-read", "me"],
        vec!["pin", "me", "2"],
        vec!["edit", "me", "3", "note"],
        vec!["forward", "me", "Example", "3"],
    ] {
        assert_eq!(invoke(&args)["error"]["code"], "confirmation_required");
        let mut preview = args.clone();
        preview.push("--dry-run");
        assert_eq!(invoke(&preview)["dry_run"], true);
        let mut denied = args.clone();
        denied.extend(["--yes", "--read-only"]);
        assert_eq!(invoke(&denied)["error"]["code"], "read_only");
    }
}
#[test]
fn invite_link_parse_never_echoes_hash() {
    let (output, _) = run(&["join", "t.me/+SecretHash999"]);
    assert!(output.stderr.is_empty());
    let raw = String::from_utf8(output.stdout).unwrap();
    assert!(!raw.contains("SecretHash999"), "{raw}");
    let value: Value = serde_json::from_str(&raw).unwrap();
    assert_eq!(value["error"]["code"], "session_missing");

    let (output, _) = run(&["join", "https://t.me/joinchat/Bad!Hash999"]);
    assert!(output.stderr.is_empty());
    let raw = String::from_utf8(output.stdout).unwrap();
    assert!(!raw.contains("Hash999"), "{raw}");
    let value: Value = serde_json::from_str(&raw).unwrap();
    assert_eq!(value["error"]["code"], "usage");
    let preview = invoke(&["join", "t.me/+SecretHash999", "--dry-run"]);
    assert_eq!(preview["dry_run"], true);
    assert_eq!(preview["invite"], true);
    assert!(!preview.to_string().contains("SecretHash999"));
    let invite = invoke(&["invite", "me", "--create", "--dry-run"]);
    assert_eq!(invite["dry_run"], true);
    assert_eq!(invite["create"], true);
}
#[test]
fn create_chat_preview_and_validation() {
    let group = invoke(&[
        "create-group",
        "Example",
        "--about",
        "Notes",
        "--user",
        "@alpha",
        "--user",
        "@beta",
        "--dry-run",
    ]);
    assert_eq!(group["dry_run"], true);
    assert_eq!(group["kind"], "group");
    assert_eq!(group["title"], "Example");
    assert_eq!(group["about"], "Notes");
    assert_eq!(group["users"], serde_json::json!(["@alpha", "@beta"]));
    let channel = invoke(&["create-channel", "Example", "--dry-run"]);
    assert_eq!(channel["kind"], "channel");
    assert_eq!(channel["users"], serde_json::json!([]));
    assert_eq!(
        invoke(&["create-group", "Example", "--user", "@EXAMPLE", "--dry-run"])["error"]["code"],
        "blocked_peer"
    );
    for args in [
        vec!["create-group", "--dry-run"],
        vec!["create-channel", "--user", "@alpha", "--dry-run"],
        vec![
            "create-group",
            "Example",
            "--about",
            &"x".repeat(256),
            "--dry-run",
        ],
    ] {
        assert_eq!(invoke(&args)["error"]["code"], "usage", "{args:?}");
    }
    assert_eq!(
        invoke(&["create-group", "Example", "--yes"])["error"]["code"],
        "session_missing"
    );
}
#[test]
fn delivery_preview() {
    let v = invoke(&["send", "id:-42", "안녕", "--line", "2", "--dry-run"]);
    assert_eq!(v["peer"], "-42");
    assert_eq!(v["messages"], 2);
    assert_eq!(v["delivery"], "not_started");
    assert_eq!(
        invoke(&["send", "--chat", "me", "--text", "hello", "--dry-run"])["resolved"],
        false
    );
}

#[test]
fn local_sync_requires_one_exact_chat() {
    for args in [
        vec!["find", "word", "--sync"],
        vec!["find", "@example", "--sync"],
        vec!["top", "--sync"],
        vec!["timeline", "--sync"],
        vec!["top", "me", "@example", "--sync"],
        vec!["top", "me", "--sync", "--chat", "@example"],
    ] {
        assert_eq!(invoke(&args)["error"]["code"], "usage", "{args:?}");
    }
    for args in [
        vec!["find", "--sync", "--chat", "@example", "word"],
        vec!["find", "--sync", "@example", "word"],
        vec!["top", "--sync", "--chat", "me"],
        vec!["top", "me", "--sync"],
        vec!["timeline", "--sync", "--chat", "me"],
    ] {
        assert_eq!(
            invoke(&args)["error"]["code"],
            "session_missing",
            "{args:?}"
        );
    }
    for args in [vec!["find", "word"], vec!["top"], vec!["timeline"]] {
        assert_eq!(
            invoke(&args)["error"]["code"],
            "archive_missing",
            "{args:?}"
        );
    }
}

#[test]
fn usage_errors_name_context_without_echoing_values() {
    let v = invoke(&["send", "me", "private-text-8210", "--yes"]);
    assert_eq!(v["error"]["code"], "usage");
    let m = v["error"]["message"].as_str().unwrap();
    assert!(m.contains("--yes"), "{m}");
    assert!(m.contains("send"), "{m}");
    assert!(!m.contains("private-text-8210"), "{m}");
    let v = invoke(&["read", "me", "--limt", "5"]);
    assert_eq!(v["error"]["code"], "usage");
    let m = v["error"]["message"].as_str().unwrap();
    assert!(m.contains("--limt"), "{m}");
    assert!(m.contains("read"), "{m}");
    assert!(m.contains("--limit"), "{m}");
    let v = invoke(&["01012345678"]);
    assert_eq!(v["error"]["code"], "usage");
    let m = v["error"]["message"].as_str().unwrap();
    assert!(!m.contains("01012345678"), "{m}");
    let (out, _) = run(&["send", "me", "private-text", "--yes"]);
    assert_eq!(out.status.code(), Some(1));
    assert!(out.stderr.is_empty());
}

#[test]
fn watch_cache_flag_reaches_session_check() {
    let (output, _) = run(&["watch", "me", "--cache", "--timeout", "1"]);
    assert!(output.stderr.is_empty());
    let value: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(value["error"]["code"], "session_missing");
}

#[cfg(unix)]
#[test]
fn fake_watch_lock_blocks_second_watcher_and_login_or_logout() {
    use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
    let root = tempfile::tempdir().unwrap();
    let config = root.path().join("config.toml");
    std::fs::write(&config, "block_write=['@Example']\n").unwrap();
    let state = root.path().join(".config/tgram/default/state");
    std::fs::create_dir_all(&state).unwrap();
    std::fs::set_permissions(&state, std::fs::Permissions::from_mode(0o700)).unwrap();
    let lock_path = state.join("watch.lock");
    let lock = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(&lock_path)
        .unwrap();
    std::fs::write(&lock_path, "424242").unwrap();
    lock.try_lock().unwrap();

    let run = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_tgram"))
            .env_clear()
            .env("HOME", root.path())
            .env("USERPROFILE", root.path())
            .env("TGRAM_CONFIG", &config)
            .args(args)
            .stdin(Stdio::null())
            .output()
            .unwrap()
    };
    let output = run(&["watch", "me", "--cache", "--timeout", "1"]);
    assert!(output.stderr.is_empty());
    let value: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(value["error"]["code"], "busy");
    let message = value["error"]["message"].as_str().unwrap();
    assert!(message.contains("watcher"), "{message}");
    assert!(message.contains("424242"), "{message}");

    for args in [vec!["logout"], vec!["logout", "--yes"], vec!["login"]] {
        let output = run(&args);
        assert!(output.stderr.is_empty());
        let value: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(value["error"]["code"], "busy", "{args:?}");
        let message = value["error"]["message"].as_str().unwrap();
        assert!(message.contains("Stop the watcher first"), "{message}");
    }
    let output = run(&["whoami"]);
    let value: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(value["error"]["code"], "session_missing");
    drop(lock);
}

#[cfg(unix)]
#[test]
fn session_lock_wait_reports_only_after_one_second_and_no_wait_is_immediate() {
    use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
    let root = tempfile::tempdir().unwrap();
    let config = root.path().join("config.toml");
    std::fs::write(&config, "api_id=1\napi_hash='fixture'\n").unwrap();
    let profile = root.path().join(".config/tgram/default");
    let state = profile.join("state");
    std::fs::create_dir_all(&state).unwrap();
    std::fs::set_permissions(&state, std::fs::Permissions::from_mode(0o700)).unwrap();
    let session = profile.join("account.session");
    std::fs::write(&session, "not a sqlite database").unwrap();
    std::fs::set_permissions(&session, std::fs::Permissions::from_mode(0o600)).unwrap();
    let lock_path = state.join("session.lock");
    let lock = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(&lock_path)
        .unwrap();
    lock.try_lock().unwrap();
    let command = || {
        let mut command = Command::new(env!("CARGO_BIN_EXE_tgram"));
        command
            .env_clear()
            .env("HOME", root.path())
            .env("USERPROFILE", root.path())
            .env("TGRAM_CONFIG", &config)
            .args(["send", "me", "hello", "--json"])
            .stdin(Stdio::null());
        command
    };
    let started = std::time::Instant::now();
    let immediate = command().arg("--no-wait").output().unwrap();
    assert!(started.elapsed() < std::time::Duration::from_secs(1));
    assert!(immediate.stderr.is_empty());
    let value: Value = serde_json::from_slice(&immediate.stdout).unwrap();
    assert_eq!(value["error"]["code"], "busy");
    assert_eq!(value["delivery"], "not_started");
    assert!(value.get("lock_waited_seconds").is_none());

    let child = command().stdout(Stdio::piped()).spawn().unwrap();
    std::thread::sleep(std::time::Duration::from_millis(1150));
    drop(lock);
    let output = child.wait_with_output().unwrap();
    assert!(output.stderr.is_empty());
    let value: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(value["error"]["code"], "unsafe_session");
    assert_eq!(value["delivery"], "not_started");
    let waited = value["lock_waited_seconds"].as_f64().unwrap();
    assert!(waited > 1.0, "{waited}");
}
