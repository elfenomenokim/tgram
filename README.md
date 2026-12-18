<div align="center">

<img src="https://raw.githubusercontent.com/elfenomenokim/tgram/main/docs/logo.svg" width="96" alt="tgram">

# tgram

An unofficial Telegram CLI for reading conversations and verifying sends from your terminal.

[한국어](README.ko.md) · Rust 2024 · MTProto

[![license](https://img.shields.io/github/license/elfenomenokim/tgram)](LICENSE)

[Install](#install) · [Quick start](#quick-start) · [Reference](#reference) · [Comparison](#why-tgram)

</div>

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="https://raw.githubusercontent.com/elfenomenokim/tgram/main/docs/demo/dark.png">
    <img src="https://raw.githubusercontent.com/elfenomenokim/tgram/main/docs/demo/light.png" width="820" alt="Search two synthetic messages and preview a send without connecting">
  </picture>
</p>

## Install

With stable Rust and a C compiler for the bundled SQLite:

```sh
cargo install tgram --locked
```

From a source checkout, use `cargo install --locked --path .`. No Python, bot or background service is needed.
Offline tests ran on macOS. Linux and Windows are CI targets, not verified platforms.

## Quick start

These commands work before login. The last command should fail: read-only mode
rejects a write before opening a session. The numbers and messages are synthetic.

~~~console
$ tgram --version
tgram 0.1.0
$ tgram --json send me 'First note' --line 'Second note' --dry-run
{"delivery":"not_started","dry_run":true,"messages":2,"ok":true,"peer":"me","resolved":false,"sent":[],"upload":false}
$ tgram --json reply me 25 'See you there' --dry-run
{"delivery":"not_started","dry_run":true,"messages":1,"ok":true,"peer":"me","resolved":false,"sent":[],"upload":false}
$ tgram --read-only send me hello
{"error":{"code":"read_only","message":"Writes are disabled."},"ok":false}
~~~

Get **your own** API ID and hash from [my.telegram.org/apps](https://my.telegram.org/apps).
Set `TG_API_ID` and `TG_API_HASH` locally. Run `tgram login` in a private terminal.
Enter your international phone number, code and two-step password there.
Or use `tgram login --qr` in a private ANSI terminal. Scan the one-time symbol
from Devices → Link Desktop Device. It disappears on approval or expiry;
start again if it expires. Keep terminal recording off during sign-in.
The prompts do not echo. Run `tgram whoami` to check the account.
Each client signs in independently. Do not point this CLI at another client's session.

~~~sh
tgram chats --unread
tgram read me --limit 5 --fields id,time,text --max-text 500
tgram search me meeting
tgram message https://t.me/telegram/1 --context 2
tgram watch me --limit 1 --timeout 60
tgram sync me --limit 100
tgram find 회의
tgram export notes.jsonl
tgram export notes.md --format markdown
~~~

## Reference

**Choose a chat.** Use `me` for Saved Messages, `@username`, a unique exact
title, or a signed chat ID from `chats`. Use `--chat PEER` instead of a positional
peer or `id:-42` when your caller rejects negative arguments. A Web K negative
ID may match a group and a supergroup. The command returns `ambiguous_peer`
rather than picking one. Login service messages are excluded.

| Task | Command |
|---|---|
| Overview | `chats [--unread]`, `unread`, `contacts`, `members PEER` |
| Newest first | `read PEER`, `search [PEER] QUERY` |
| Context | `message PEER ID` or `message LINK`, with `--context 0..49` on each side |
| Discussion | `thread PEER ID`, `comments PEER POST_ID`, `topics PEER` |
| Attachments | `download PEER ID FILE` resumes a matching .part file at a 512 KiB boundary. Use a new destination. |
| Text | `send PEER TEXT` or `send --chat PEER --text TEXT`, `reply PEER ID TEXT` |
| Files | `upload PEER FILE [--caption TEXT]`, `voice PEER FILE --duration SECONDS` (Ogg Opus), `album PEER PHOTO PHOTO ...` (2–10) |
| Poll and reaction | `poll PEER QUESTION OPTION OPTION ...` (2–10 choices), `react PEER ID EMOJI` (use `-` to remove) |
| Require `--yes` | `edit PEER ID TEXT`, `delete PEER ID` for everyone, `forward DESTINATION SOURCE ID`, `pin PEER ID`, `mark-read PEER`, `logout` |
| Shell | `completions bash`, `zsh`, `fish`, `powershell` or `elvish` |

Lists default to 20, maximum 100. For `read` and `search`, use `--since` with
an exclusive message ID or ISO timestamp, `--before` with a timestamp,
`--from` with a signed sender ID and `--media` with a media type such as
`photo` or `voice`. Unzoned times are UTC. Requests apply supported media,
time and known sender filters on the server, then check candidates locally.
`--scan-limit N` bounds the scan (default 1,000; maximum 10,000).
`scanned` counts candidates inspected, not matches. `exhausted: false` means
the result or scan limit stopped the search before the end was established.
Reading does not acknowledge messages. Link previews use `media_type:
web_preview`, not the photo or document embedded in the preview.

**Before sending.** Every account mutation accepts `--dry-run`. It checks local
arguments, not chat identity, permissions, file contents or server limits.
Remove it only when you mean to act. Use repeated `--line TEXT` on send/upload
for separate messages, at most five texts of 4,096 characters. Captions stay
with the file (1,024 characters). Plain text and no link preview are the default.
Use `--markdown` for text, replies, edits and captions. Send, reply, upload,
voice and poll take `--silent` and `--schedule 2030-01-01T12:00:00Z`.
For MP4 uploads, tgram reads duration and display dimensions from the movie
and video track headers. It rejects unfinished files with missing metadata.

Writes to one peer are paced 1.5 seconds apart. On a partial failure keep
`sent` and `delivery`: `not_started`, `unknown`, `sent_unverified` or
`confirmed`. For a batch, check **both** `ok` and the returned IDs. Sends
are fetched again and compared with their receipts. Scheduled confirmation
checks the queue, not future delivery. Pin, delete, react and mark-read report
RPC success, not a separate readback. Never replay a partial or uncertain send.
A confirmed send, reply, upload, album, voice, sticker, poll or forward touches
`state/watch.poke` when `state/watch.lock` is held. A running watcher checks
that file's modification time every second and catches up from its cursor, so
its own login's sends do not wait for the 30-second idle check. `edit` and
`delete` update a message already present in `state/archive.sqlite` after
Telegram confirms, without moving the archive cursor. If that local update
fails, Telegram's success stands and the JSON adds `"archive":"not_updated"`.
Respect `error.retry_after` (seconds) on `flood_wait` or `slow_mode`.
For reads, tgram waits once per command (once per daemon cycle) for a
`flood_wait` of at most five seconds and returns `waited_seconds` in JSON.
Use `--flood-wait 0` to disable this, or 1–5 to lower the limit. Writes, the
interactive UI and sync with pruning never retry.

**Scheduled messages.** Use `scheduled PEER` to list the queue, earliest
first. Use the returned `scheduled_id` in `cancel PEER scheduled:7 --yes` or
`reschedule PEER scheduled:7 --schedule 2030-01-01T12:00:00Z --yes`.
Here 7 is a placeholder. Choose a time more than ten seconds ahead.
Both commands check the queue again. A scheduled receipt keeps its legacy
`id` and adds `scheduled: true`, `scheduled_id` and `scheduled_at`.
Never use the number alone with `delete`: it may identify an unrelated
delivered message. Delete refuses tagged IDs and numbers still in that chat's
queue, but cannot recognize a bare number that has since left the queue.

### Profiles and storage

`--profile work` selects `~/.config/tgram/work/config.toml`. The default
profile is `default`. A minimal restricted profile, after login:

~~~toml
read_only = true
allow = ["me", "@example"]
block = ["-1000000000042"]
block_write = ["@example"]
~~~

- `api_id` (integer), `api_hash`, optional `phone` and `env_file` can supply
  credentials. Process variables `TG_API_ID`, `TG_API_HASH`, `TG_PHONE` win
  over the named key=value file, then TOML. A configured phone must match.
- `session` and `state` default to `account.session` and `state/` under the
  profile directory. Use different paths per account. `--config FILE`
  changes the settings file, not the profile directory. Environment equivalents:
  `TGRAM_PROFILE`, `TGRAM_CONFIG`, `TGRAM_SESSION`, `TGRAM_STATE`.
- `TGRAM_READ_ONLY=1` or `--read-only` forbids account changes, not local files.
  `TGRAM_ALLOW`, `TGRAM_BLOCK`, `TGRAM_BLOCK_WRITE` append comma-separated
  entries. Prefer signed IDs. Allow accepts these, handles or `me`; block also
  checks aliases, titles and numeric variants. Blocks win. Restricting chat
  access does not redact other people quoted in an allowed conversation.
- Protect configuration, session and plaintext archives. Use mode 0600 on Unix.
  One network command holds the session locks and commands stay serialized among
  themselves. A running `watch` takes `state/watch.lock` for its lifetime; it takes
  the session locks only while starting, switches to an in-memory session overlay
  after identifying, and releases them, so `chats`, `read`, `sync` and other commands
  can run beside it. A second watcher gets `busy` naming the running watcher's PID.
  `login` and `logout` refuse while a watcher runs, telling you to stop it first.
  The shared flood cooldown still applies to both the watcher and other commands.
  Other commands wait up to 10 seconds for a busy session lock, polling every 75 ms;
  `--no-wait` returns `busy` immediately. `login` and `logout` and the watcher lock
  never wait. The wait happens before connecting or sending, so a busy write keeps
  `delivery: "not_started"`. When the wait exceeds one second, JSON adds
  `lock_waited_seconds`.

### Archive and watch

`sync PEER` first saves the newest page, then takes the next messages after
the saved ID, oldest first. Use `sync PEER --backfill` repeatedly for older
pages until `older_exhausted` is true. `sync PEER --refresh` rechecks the
latest cached IDs for edits and removes unavailable messages from the local
index. Each mode takes up to `--limit` per chat. Pass several peers or
`sync --unread` for all permitted unread dialogs. Requests are paced.

`find`, `top` and `timeline` accept `--sync` with one exact chat, given by
`--chat PEER` or a positional peer (`find --sync PEER QUERY`,
`top --sync PEER`, `timeline --sync PEER`). tgram resolves that chat once,
syncs it in pages of 100 messages until the newest message is reached (at most
20 pages, paced like other requests), then queries only that chat. `--limit`
limits the answer, not the sync pages. A chat with no archive takes up to 20
history pages backwards under the same rules. The answer adds
`"sync":{"fetched":N,"complete":true|false,"older_complete":true|false}`.
`complete` covers catching up to the newest message; `older_complete` mirrors
the archive's `older_exhausted` value. While either is false, `note` gives the
`tgram sync ...` command to continue, and while `older_complete` is false it
keeps the `tgram sync PEER --backfill` command even when a later `--sync`
reports `complete:true`. A missing or ambiguous chat is a usage error; if any
sync page fails, the error returns with no query results, while pages already
stored stay stored. Without `--sync`, these commands read only the local archive
and never connect.
`find QUERY` reports the local snapshot's per-chat range and count in
`coverage`, even when nothing matches. A range is not proof of no gaps. FTS5 trigrams find `회의일` inside `다음주회의일정표`;
one or two characters use literal substring search. Filter `find` and `export`
by signed ID with `--chat`. Export creates a new JSONL or Markdown file;
field and text limits apply to stdout, not exported files.

`watch PEER` listens for pushed updates, with JSONL events `ready`, `message`
and `end`. It reads history at startup and to repair gaps, advancing only
past seen IDs. Save the last ID for `--after ID` across process restarts.
Use `--timeout SECONDS`, `--limit N` or `--exec PROGRAM`. The program receives
one event on stdin, without a shell. A nonzero status stops the watch.
A message deleted before recovery may be unavailable. Because Telegram may send
updates to only one connection of an account, the watcher also asks for messages
after its cursor with the existing catch-up after any reconnect or gap,
whenever `state/watch.poke` changes (checked once a second), and whenever no
update has arrived for 30 seconds; its cursor prevents printing a message twice.
Before `ready`, after switching to the in-memory session overlay, it asks
Telegram for `updates.getState`, installs that state in the overlay and starts
its update stream with catch-up from it. It then uses the existing startup
catch-up from the local cursor described below. Stale update state in the
session file therefore does not delay the first live message. The watcher keeps
the session file open for reads and no longer holds its locks during the stream.

Add `watch PEER --cache` to keep one chat in the local archive. On start it
opens the archive and reads its saved cursor; a never-synced chat first takes
up to 20 history pages backwards like `--sync`. It catches up from the cursor
in 100-message pages until newest (paced like `--sync`), then follows live
updates. Each new row and the archive cursor commit in one transaction before
its JSON line is emitted; rows already in the archive are skipped. Edits and
deletions update only this chat in the archive. After a reconnect or update
gap it catches up again before continuing, and a message is never emitted
twice. Archive SQLite connections use a busy timeout, the stored cursor never
moves backwards, and a stale page cannot overwrite a newer edit or resurrect a
deleted message. Without `--cache`, `watch` behaves as before.

### Managing chats

`folders` lists folders. Use `folder-create NAME PEER ...`, `folder-add PEER ID`,
`folder-remove PEER ID` or `folder-delete ID` for personal folders. Deleting
a folder does not delete its conversations. Shared folders are listed only.

- `archive PEER` and `unarchive PEER` move chats, not local snapshots.
  `mute PEER` is indefinite unless you pass `--duration SECONDS`; `unmute PEER`
  enables notifications. Use `join @handle` for a public chat, or `join` with a
  `t.me/+HASH` or `t.me/joinchat/HASH` link for a private invite. Without `--yes`
  an invite link only shows `title`, `kind`, `member_count` and `approval_needed`
  (`joined: false`) and joins nothing; `--yes` joins. The block policy is checked
  against the resolved chat first, and an invite that hides the chat identity is
  refused when the policy cannot be checked. `leave PEER` leaves a group or channel; `delete-chat PEER --yes` deletes one you created, for everyone.
- `invite PEER` lists the active invite links of a chat you administer, with
  `count` and `invites`; `invite PEER --create --yes` creates a link and returns
  it. Invite hashes are never included in error messages or logs.
- `create-group TITLE [--about TEXT] [--user PEER ...]` makes a group and
  `create-channel TITLE [--about TEXT]` makes a broadcast channel. Both require
  `--yes`; `--dry-run` prints the planned request. Success prints `chat_id`; a
  result Telegram does not confirm keeps `delivery: "unknown"` and is never retried.
- `ban`, `unban`, `kick`, `promote` and `demote` take `GROUP USER`.
  Use a supergroup or channel; `kick` also accepts basic groups. Promotion
  replaces admin rights with pin and delete permissions. Unban clears restrictions.
- `stickers` lists packs. `stickers --emoji 🌙` searches by emoji;
  `stickers --pack NAME` lists exact document IDs. Use `sticker PEER NAME ID`.

Preview these changes with `--dry-run`. They all require `--yes`. Group and
folder actions report RPC results, not membership or permission readbacks.
Saved Messages reactions are tags; a Premium refusal is `premium_required`.

### Local analysis and retention

~~~sh
tgram find 'report [0-9]+' --regex
tgram top --limit 10 --yaml
tgram timeline --by hour
tgram sync --unread --parallel 2
tgram daemon --unread --interval 300
tgram prune --keep 500 --dry-run
~~~

`top` counts messages per sender. `timeline` groups by UTC hour or day
(default). Both accept `--chat` (a marked chat ID, or any exact peer with
`--sync`). Regex uses regex-lite syntax and scans stored messages. Use `--yaml`
instead of JSON for one-shot commands.

`--parallel 1..4` bounds concurrent syncs (default 1). Starts are staggered;
a failure leaves already committed chats in `synced`. The foreground
`daemon` runs read-only sync for named chats or `--unread`, releasing the
session between rounds. The default pause is 300 seconds; use `--cycles N`
to stop. It stops on a flood wait beyond the short read allowance.

`prune --keep N` retains the newest N messages per permitted chat. Preview
counts with `--dry-run`, optionally using `--chat ID`. Add `--yes` to remove
older local copies and their index entries. `sync --keep N --yes` applies
the same rule after syncing each selected chat. Neither deletes messages on
Telegram. Backfill can fetch older history again if still available.

### Interactive terminal

`tgram ui` shows recent chats. Enter a number to open one; use `older`,
`newer`, `latest`, `back` and `q`. `reply N TEXT` targets a displayed row and
requires typing `send`. `--read-only` disables replies. `play N` downloads a
voice note to a temporary file and waits for an installed player (ffplay,
mpv, afplay or paplay). The player must support Ogg Opus. Add an optional speed
from 0.5 to 2.0 after the row number, for example `play 1 1.5`. ffplay receives
`-af atempo=RATE`, mpv receives `--speed=RATE`, and afplay receives `-r RATE`.
paplay has no rate option, so it is skipped when a rate is given; without a
rate it remains a fallback. If no capable player is installed, tgram returns a
one-line `playback_failed` message and plays nothing. An invalid rate prints
one line of help and plays nothing.

### Agents

Pipes receive JSON. Use `--json` on a terminal. Exit 0 means success, 1 means
failure. Errors use `{"ok":false,"error":{"code":"...","message":"..."}}`.
Unknown options and invalid usage keep code `usage` and exit 1, naming the
option, subcommand and closest valid option when there is one. Usage errors
never echo message text, phone numbers, codes or other argument values.
`--fields id,text` selects row properties. `--max-text N` caps total text
characters per response or event, marking shortened output `truncated:true`.
Receipts retain IDs. Start `tgram --profile work --max-text 2000 mcp` for
newline-delimited JSON-RPC over stdio. Tools: chats, unread, read, search,
message, topics, find and preview. The server cannot send, choose a different
profile, run a hook or export a file.

## Why tgram

A terminal timeout is a poor reason to send twice. tgram keeps the IDs that
came back before an error and checks them in the destination. For other needs:

| Reference | Comparable tgram path | Where the reference goes further |
|---|---|---|
| [tgcli](https://github.com/dgrr/tgcli) | Paced parallel sync, retention, folders, stickers, moderation, group creation and private invites | — |
| [tg-cli](https://github.com/jackwener/tg-cli) | Regex search, top senders, hourly and daily timelines, YAML | More built-in report presets |
| [tg](https://github.com/paul-nameless/tg) | Interactive chat selection, replies, voice playback and speed | A fuller keyboard UI |
| [telegram-sync-cli](https://github.com/neoromantic/telegram-sync-cli) | QR sign-in, local search, foreground read-only sync daemon | Real-time cache updates and voice transcription; our daemon syncs periodically |

Compared with the projects' documentation and source on 2026-12-17. The
table describes commands, not live server acceptance. Only the two CLIs
listed below were also timed.

### Measurements

Apple M5 Pro, macOS 27.0, 2026-12-17. Medians of 15 interleaved runs after
one warm-up. Each process wrote to a file. Wall time covers spawn through
exit; RSS is per-process peak from `wait4`. The same synthetic chat was loaded
into each native cache. All 100 texts matched. These are **offline** lookups,
not Telegram network timings.

| CLI | Startup | Peak RSS | 100 rows | Peak RSS |
|---|---:|---:|---:|---:|
| tgram (current source) | 6.85 ms | 6.61 MiB | 6.34 ms | 9.95 MiB |
| tgram 0.1.0 (baseline) | 7.19 ms | 8.02 MiB | 7.01 ms | 10.33 MiB |
| tgcli 0.3.7 | 9.19 ms | 11.73 MiB | 28.21 ms | 17.62 MiB |
| tg-cli 0.6.0 | 345.72 ms | 68.64 MiB | 226.05 ms | 68.33 MiB |

Startup: `--version`. Reads: `tgram find sample --limit 100 --json`,
`tgcli --output json messages search sample --limit 100` (reported FTS off),
and `tg search sample --limit 100 --json` from kabi-tg-cli. Rust release builds
and an isolated Python environment. Both tgram builds report 0.1.0;
the baseline is the build saved before pagination and archive extensions.
No live account was used in this benchmark. Compare runs in the same table:
host load changes absolute timings.

## Limits

Channel reads, search and startup gap recovery were exercised live.
QR sign-in, admin rights, reconnects, video playback and all server permissions
have not been verified end to end. No Telethon session import or secret chats.
Use the original client to check uncertain results.

[Contributing](CONTRIBUTING.md): run `cargo test --locked`.

[MIT license](LICENSE).

Unofficial. Not affiliated with or endorsed by Telegram.
