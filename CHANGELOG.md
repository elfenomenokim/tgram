# Changelog

## 0.1.2 - 2026-12-18

### Fixed

- On Windows, the busy message for a second watcher names the running watcher's PID.

## 0.1.1 - 2026-12-18

### Added

- `delete-chat PEER --yes` deletes a group or channel you created, for everyone.

## 0.1.0 - 2026-12-18

### Added

- Independent phone and two-step sign-in, named profiles and exact chat selection.
- Bounded paginated history filters, context, topics, replies and push-based JSONL watch with gap recovery.
- Terminal QR sign-in and MP4 video attributes.
- Paced multi-chat and unread sync, resumable backfill, recent snapshot refresh and archive coverage.
- Local previews, per-chat pacing and delivery receipts for sends.
- Opt-in SQLite archive, Korean substring search and Markdown or JSONL export.
- Read-only MCP tools, output limits and shell completions.

- Concurrent sync, explicit local retention and pruning, periodic read-only sync.
- Regex search, top senders, timelines and one-shot YAML.
- Folder, chat, sticker and moderation commands; interactive browsing, replies and voice playback.
- Specific Premium and permission errors, channel-post names and one-message gap repair.
- `--sync` on `find`, `top` and `timeline` resolves one exact chat, syncs it once and queries only that chat.
- `play N RATE` in the interactive terminal plays voice messages at 0.5 to 2.0 speed.
- Usage errors name the option, subcommand and closest valid option without echoing argument values.
- `find`/`top`/`timeline --sync` page in 100-message batches up to 20 pages and report `sync.fetched`/`complete` with a continuation note.
- Playback rate also sets afplay `-r`; paplay is skipped when a rate is requested.
- `watch --cache` pages from the archive cursor, caches each new row with its cursor before printing, updates edits/deletes for that chat only and repairs gaps without duplicates.
- `watch` takes `state/watch.lock`, switches to an in-memory session overlay after startup so other commands run beside it, refuses a second watcher with its PID and makes login/logout ask to stop it first.
- Watcher idle 30-second and reconnect catch-up requests missed messages after its cursor without duplicates; it respects and writes the shared flood cooldown.
- Archive SQLite uses a busy timeout, monotonic cursors and revision/tombstone guards so a stale writer cannot undo an edit or deletion.
- `sync.older_complete` reflects the archive's `older_exhausted`; the backfill note stays while older history is incomplete.
- `watch` fetches the server's `updates.getState` into its memory overlay before `ready` and starts its update stream with catch-up from that state, so a stale session-file state does not delay the first live message.
- Confirmed send, reply, upload, album, voice, sticker, poll and forward touch `state/watch.poke` while `state/watch.lock` is held; a watcher checks it once per second and catches up without repeats.
- `edit` and `delete` update an already archived message after Telegram confirms without moving the archive cursor; a local failure keeps success and adds `"archive":"not_updated"`.
- Commands wait up to 10 seconds for a busy session lock (polling every 75 ms), with `--no-wait` for the immediate `busy`; waits above one second report `lock_waited_seconds`.
- `join` accepts `t.me/+HASH` and `t.me/joinchat/HASH` links: without `--yes` it previews title, kind, member count and approval requirement; joining checks the resolved chat policy first and refuses when identity cannot be checked, and invite hashes never appear in errors or logs.
- `invite PEER` lists active exported links for a chat the account administers; `invite PEER --create --yes` creates a link.
- `create-group TITLE [--about TEXT] [--user PEER ...]` and `create-channel TITLE [--about TEXT]` require `--yes`, preview with `--dry-run`, print the new `chat_id`, and never retry an uncertain result (`delivery: "unknown"`).

No public release yet.
