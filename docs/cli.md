# CLI

Every command of `lc`, the core's binary (the `limora-core` crate): running the core, working with its sessions, and repairing recording files.

- [Commands](#commands)
- [The core](#the-core)
- [Sessions](#sessions)
- [Commands to run again](#commands-to-run-again)
- [Session limits](#session-limits)
- [Limits](#limits)
- [Session behavior](#session-behavior)
- [Recording files](#recording-files)
- [Compaction](#compaction)

Examples run an installed `lc`; from a checkout use `cargo run -p limora-core --bin lc --`.

## Commands

```text
lc                          list live sessions (same as lc ls)

The core
  lc serve                  run the core in the foreground; sessions outlive it
  lc stop                   stop the core; sessions keep running
  lc restart                start the core in the background, stopping a running one first
  lc status                 whether it runs: pid, root, this lc's version, session counts

Sessions
  lc ls [--all]             live sessions; --all adds ended ones
  lc new [DIR] [-- CMD]     start a session in DIR (default: here) running $SHELL or CMD
  lc attach SESSION         use it in this terminal (Ctrl-] detaches)
  lc read SESSION           print its text
  lc send SESSION [TEXT]    type TEXT and Enter, or send stdin as it is
  lc receipt SESSION ID     what became of an earlier send
  lc resize SESSION 120x40  resize it
  lc end SESSION            end its program
  lc info SESSION           its process, size and folders
  lc spaces                 the window's spaces and their live sessions

Commands to run again after a reboot or a crash
  lc restore ls             the list
  lc restore add COMMAND    add one, in quotes; * matches anything
  lc restore rm COMMAND     remove one, as ls shows it

What a session's programs may use together
  lc limit                  the default for new sessions
  lc limit SESSION          one session's own limit
    --memory 4G --cpu 2     set it; none removes it

Recording files
  lc recording show|verify|checkpoint|compact|init|record|resize FILE
```

- `--root DIR` picks the data folder. It defaults to `$XDG_DATA_HOME/limora`, else `~/.local/share/limora`, the same folder the window uses. It goes before or after the command, but not after `--`.
- `--json` prints JSON. It is the default when output is not a terminal, so scripts get JSON without asking; only `attach` needs the flag in a pipe. `ls`, `status`, `new`, `read`, `spaces`, `restore`, `limit`, `stop` and `restart` print text for a person, `attach` draws the terminal, and the rest print JSON.
- `SESSION` is a session's id, any unique start of one (8 characters is what `ls` shows), its terminal title (or program name), or the path of a session's folder. An exact id beats a prefix, a prefix beats a title, and a live session beats an ended one with the same title. A name that matches several sessions lists them. Titles ignore case. Anything with a `/` is read as a path, never a title. A folder path works with no core running.

## The core

```sh
lc restart
lc new ~/src/app
lc ls
lc attach a1b2c3d4
```

- `serve` creates the root, and its parents, if needed. An existing root must be owned by your user with private permissions (normally mode 0700).
- `stop` sends the core SIGTERM and waits up to 5 s for its lock to be released. It finds the core as the process holding `ROOT/core.lock` (from `/proc/locks`; on a Mac, the process listening on the core's socket). Workers run in their own OS sessions, so shells keep running.
- `restart` stops a running core, then starts `lc serve` detached with the same binary and waits up to 5 s for its socket. If it does not come up, run `lc serve` to see why.
- Running `limora FOLDER` starts `lc serve --root ROOT` when no core answers. A window that is already open does not, so `restart` is needed after `lc stop`, after rebuilding the core and after changing `core.json`. A running core keeps launching workers from the build it started with.
- The core holds a single-instance lock, refuses a root others can read, and never replaces a regular file at `core.sock`. Commit hints from workers use `notify.sock`; if it cannot be set up, the core reads each journal every 25 ms instead.
- A core whose `core.sock` is removed or replaced stops within about 2 s, so a new one can start. Sessions keep running.
- A core can be killed and restarted with the same root while shells keep running. Attachments reconnect on their own, pin the recording identity and resume after their last fully applied event.

## Sessions

- `new` runs `$SHELL` (falling back to `/bin/sh`) unless a command follows `--`; arguments after `--` go straight to the program. `--size COLSxROWS` sets the size (default 80x24). It prints the new session's short id, or the full receipt with `--json`.
- `new --request-id UUID` deduplicates creation, including concurrent requests and core restarts. If an answer is lost, repeat with the same id: it names the existing session (`"reused": true`) and never starts another command, even when the first start failed.
- `ls` shows each session's short id, state, space, title and starting folder. States are `live`, `lost` (recorded as running, but its worker does not answer), `ended`, `replaced` (continued in a revived session, see below) and `broken` (the recording cannot be read, for example because another version of the terminal engine wrote it). `ls` hides ended and replaced ones unless `--all`. Damaged recordings never hide healthy ones.
- `attach SESSION --json` is a passive JSON observer. It exits after publishing the final recorded state and tells a disconnected worker from a recorded exit.
- One interactive attachment controls input and size per session. Reconnecting replaces its controller token, and stale tokens cannot submit new controls. A second interactive attachment is refused, so close the session's pane in the window (Detach in its sidebar menu) before `lc attach`. Other attachments may observe with `--json`. `send`, `resize` and `end` talk to the worker directly and bypass this ownership.
- `read` prints the terminal's text as recorded, from the first row; past 50,000 rows it replays the whole recording for that. It never runs stored escape sequences on your terminal.
- `send SESSION TEXT...` joins the words with spaces and presses Enter; `--no-enter`, placed before SESSION, leaves Enter off. Everything after SESSION is text, flags included. With no TEXT it sends stdin byte for byte.
- Each send is at most `max_input` bytes (1 MiB by default) and gets a request id and a delivery receipt. The result is `written`, or `partial` with the byte count if the program stopped reading or was too slow, or `not_written`. `written` means the PTY accepted the bytes, not that the program processed them. A receipt reads `uncertain` while the send is under way, and stays so if the worker died or failed while writing, when some bytes may have arrived. A send refused because the worker is busy or its input queue is full writes nothing. Nothing is retried; reusing an id with `--request-id` returns its existing receipt without sending again. If the answer is lost, `lc receipt SESSION ID` reads the receipt, from the recording when the worker is gone. A recording older than schema version 3 keeps no receipts, so it prints `null`, as an unknown id does.
- `end` kills the foreground process group and the original child's group. Daemonized or unrelated processes are out of scope.
- `info` separates a connected worker from a recovered recording. Recorded process details are historical evidence, not a liveness check; read-only inspection never restarts a command.
- `spaces` reads `ROOT/spaces.json`, which the window writes; `lc` never changes it. A session belongs to the space whose folder, or one of whose worktrees, is the deepest one holding the folder it started in.
- The CLI renders emulator cells; it does not replay raw program output or terminal effects onto the host terminal. It supports basic keyboard input, colors, Unicode, resizing and bracketed paste. Selection, scrollback navigation and mouse reporting exist only in the desktop window.

## Commands to run again

```sh
lc restore add "npm run dev"
lc restore add "cargo run *"
lc restore ls
lc restore rm "npm run dev"
```

A session whose shell was running a listed command when the machine or its worker went down comes back with that command typed into its shell. The list starts empty. It is kept in `ROOT/restore.json` by the core, which must be running to show or change it; a change counts at once. **Settings → Core** in the window edits the same list.

- The core brings these sessions back itself, with or without a window: all of them when it starts, and one whose worker crashed within about 10 s. One that is lost again within a minute of coming back is left as it is.
- An entry matches the whole command, word for word. `*` stands for any text, spaces included, and `npm run dev *` also matches `npm run dev`. An entry cannot start with `*`.
- Variables are not compared, and the entry decides what runs: `PORT=3000 npm run dev` matches `npm run dev` and comes back as `npm run dev`, while the entry `PORT=3000 npm run dev` comes back with the variable.
- Only a single command can be listed or run again. One in a pipeline or with its output redirected is not run.
- A program that is not run again is named in the restored session: `restored after restart · npm run dev was running`.
- A command that ends on its own is not started again.
- Sessions started by an older build do not record their command, so theirs is not run again.

## Session limits

```sh
lc limit --memory 8G --cpu 4
lc limit a1b2c3d4 --memory 2G
lc limit a1b2c3d4 --memory none
lc limit a1b2c3d4
```

There is no limit until you set one. Without SESSION the limit is the default: each new session starts with a copy of it, and sessions already running keep theirs. With SESSION it is that session's own, and changes it while it runs. **Settings → Core** in the window sets the default too.

- `--memory` takes bytes or a size such as `512M` or `4G` (powers of 1024), at least 16 MiB. `--cpu` takes how many CPUs the session may keep busy, such as `2` or `0.5`. A part left out stays as it is.
- The limit covers everything started in the session, together. At the memory limit Linux stops a program, usually the one using the most; the shell and its history stay, and the pane says `stopped a program at the 4 GiB memory limit`. A limited session does not use swap. At the CPU limit programs run slower.
- It does not cover the worker, which holds the scrollback, nor programs that run elsewhere on the session's behalf, such as containers and systemd services.
- The default is kept in `ROOT/limit.json` and a session's own in its folder; a revived session keeps the limit it had. The core must be running to show or change them.
- It needs Linux, a release build, systemd's user session and control groups version 2. Without them a session that should have a limit starts without one and says why in its pane, and setting one on a running session is refused. So is a session started by an older build. `in_force` in the JSON says whether a session is held to its limit now.

## Limits

Resource limits come from `ROOT/core.json`, read when `lc serve` starts and by the window and every other `lc` command on launch, so a custom frame size applies to both ends. **Settings → Core** in the window edits the file. Omitted fields keep their default; unknown fields, or values outside their range, stop the core, the window and every `lc` command except `lc recording`, with the file named. The core passes its limits to the workers it starts. `max_requests`, `max_attached` and `max_recordings` must be at least 1. `lc status --json` prints the limits `core.json` gives now; a running core keeps the ones it started with.

```json
{ "max_recordings": 4096, "response_frame": 33554432 }
```

| Field | Default | Meaning |
| --- | --- | --- |
| `max_requests` | 256 | Short core requests handled at once; extra connections are closed |
| `max_attached` | 2048 | Attached panes streaming at once |
| `max_recordings` | 4096 | Recordings under one root |
| `viewer_queue_events` | 1024 | Journal events (16 to 1048576) a recording's viewers may trail by before they resume from the journal; each event is at most 64 KiB and shared by all viewers, so the queue is bounded per recording, not per viewer |
| `viewer_queue_bytes` | 16 MiB | Encoded event frames one recording's shared queue retains (at least 1 MiB); a frame is the event's JSON, several times its output bytes. Past it, events are announced without payload and viewers read them from the journal |
| `memory_budget` | 0 | Payload all queues and cached snapshots retain together. 0 is one eighth of system memory, at least 256 MiB; otherwise at least 64 MiB. A snapshot over the budget is served uncached |
| `tail_fallback_ms` | 250 | How long the core waits before reading a recording's journal without a commit hint from its worker (25 to 60000; above 500 changes nothing, since a heartbeat reads it every 500 ms). It only bounds the delay after a lost hint; a worker that sends no hints is polled every 25 ms |
| `parser_threads` | 0 | Terminal-state rebuilds (ANSI/VT replay) run at once; 0 is half the CPUs, at least 2 |
| `request_frame` | 16 MiB | Largest client request frame, 4096 bytes to 1 GiB. A request has 250 ms for its header and first bytes plus 125 ms per MiB it claims (8 MiB/s), so 16 MiB gets 2.25 s; the buffer grows 64 KiB at a time as bytes arrive |
| `response_frame` | 16 MiB | Largest response or update frame, 64 KiB to 1 GiB |
| `max_snapshot` | 256 MiB | Largest terminal snapshot sent to an attaching pane, at least 1 MiB |
| `worker_frame` | 16 MiB | Largest worker control frame, 4096 bytes to 1 GiB; read with the same deadline as `request_frame` |
| `max_input` | 1 MiB | Largest input or paste per request, 4096 to 16 MiB. JSON writes each byte as up to 4 characters, so `request_frame` and `worker_frame` must be at least `4 * max_input + 1024`; the file is refused otherwise |
| `worker_config` | 64 KiB | Serialized command and directory a worker may be started with, 1024 bytes to `worker_frame` |
| `max_replies` | 1 MiB | Terminal replies a worker queues for the program, at least 4096 bytes |

Limits that change what a recording means (terminal size, image storage, output event size) are fixed in the engine and not configurable.

## Session behavior

- Each session lives in its own folder under the root, named by its request id, holding `session.db`, `worker.sock` and `worker.log`, plus `session.frames.db` once it has printed much, which speeds up reading [older rows](design.md#older-rows-come-from-the-recording) and can be deleted while the session is not running. A session revived with more than 50,000 rows also has `session.earlier.json`, which names the recording its older rows are in; deleting that one's folder loses them. The core finds recordings in the root's immediate child folders.
- Deleting a session's folder ends the session: within a second its worker ends the program, as `end` does, and exits. Moving or renaming the folder, including to the trash, leaves it running.
- On Linux, a release build runs each worker and its program in a systemd user scope of their own, `limora-session-<pid>.scope` (the worker's pid), apart from the core's `limora-core-<pid>.scope`. `systemctl --user list-units 'limora-*'` lists them. A [session limit](#session-limits) is set inside it. A unit ended under memory pressure takes only its own session, which then shows as `lost`. Without a systemd user bus, workers stay in the core's unit.
- Worker status probes take at most 100 ms each, with a shared 500 ms budget per listing. A failed or skipped sample shows the session as not connected, which does not establish that its process exited. Heartbeats use the same budget, so stopped or busy workers do not force reconnects.
- Initial attachment restores a binary snapshot, including unfinished parser input, then streams committed journal events. Archived events stay available to reconnecting clients. A stalled viewer never blocks the worker's recording.
- Input is disabled while an attachment is disconnected. The worker writes what the PTY accepts and keeps the rest queued until the PTY has accepted nothing of it for 2 seconds, or 30 seconds after it reached the front of the queue; no byte is written twice or resent. Later inputs wait behind it in order.
- Terminal-generated column changes also reach the PTY. Query replies are sent only after the corresponding output commits. Size queries use current geometry at startup, after recovery and within batches that contain terminal-driven column changes. Colour queries get the colours the window last saved in `ROOT/ground.json`, or the default dark ones. The worker answers clipboard writes with permission errors where the protocol supports acknowledgements and sends no notifications; the desktop window handles OSC 52 copies and notifications for its open panes.
- Normal completion saves a final checkpoint and exit details. The original leader stays waitable until the session finishes, which keeps a safe group identity even when descendants hold the PTY open after it exits. macOS closes the terminal when the leader exits, so there the session ends at once and its descendants are stopped.
- A writer lease stops offline changes or a competing worker from interleaving events with the live owner. `recording show` and `recording verify` work during recording; recording, resizing, checkpointing and compacting a file need the lease, so run them after the worker exits.
- Live storage failures pause consumption of new PTY output, keep the pending batch, and show the error in `info`. Fixing storage resumes the batch without duplicating it. Ending stays available while paused.
- Every program in a session sees `LIMORA_SESSION`, the session's folder. At most once a second, after output or when a report lands while the screen is quiet, the worker records the program in front (`process.foreground`), the shell's folder (`process.directory`) and the agent's conversation (`process.agent`). A script run by an interpreter is named by the script, and a `sh` or `bash` launcher of a known agent by the agent; any other shell script or `-c` string stays the shell. The conversation comes from `agent.json`, which an agent's hook or plugin writes (the window adds them, see the desktop docs), and counts only when the process that wrote it is the program in front or its direct child; subagents, Cursor running another agent's hooks and a Codex nested in another Codex are ignored. An agent started with its resume arguments (`claude --resume ID`, `codex resume ID`, and the like) names its conversation without a hook, unless what follows is `latest` or a list index, which name a conversation by its place. A run that answers and quits (`claude -p`, `codex exec`) keeps no conversation.
- A `lost` session can be revived through the core's `revive` request (launching the window does this for the sessions in its saved layout, and the core itself for those that ran a [listed command](#commands-to-run-again)). The new session's first snapshot is the old recording's terminal, then a `restored after restart` line; it runs the same shell (or `$SHELL` if the session ran something else) in the folder the resumed agent reported, else the last recorded one (`process.directory`), else the starting folder, else its space's folder or your home folder, whichever still exists, while keeping the old session's `process.cwd`, which names its space, and, when a coding agent it knows (listed in the [desktop docs](desktop.md#coming-back-after-a-restart)) was in front with a recorded conversation, types that agent's resume command, such as `claude --resume ID` or `codex resume ID`, or else the listed command that was in front. Its id is derived from the old one, so asking twice returns the same session. The old recording is marked `replaced` with `replaced_by`. Taking the old recording's writer lease proves its worker is gone; a session whose worker still holds it is refused.
- Final checkpoint and exit-metadata failures also pause and retry. The worker stays connected, keeps the observed exit code and publishes `exited` only after the final writes succeed; an already saved checkpoint is not written again.

## Recording files

A recording is one SQLite file. These commands work on any of them, inside a session's folder or not, with no core.

```sh
demo="$(mktemp -d)/session.db"
lc recording init "$demo" --size 80x24
printf '\033[32mSaved terminal state\033[0m\r\n' | lc recording record "$demo"
lc recording checkpoint "$demo"
lc recording resize "$demo" 100x30
lc recording compact "$demo"
lc recording show "$demo"
lc recording verify "$demo"
```

- `record` reads raw output bytes from stdin. Each JSON receipt is flushed only after its SQLite transaction commits and the emulator applies the event.
- `show` recovers terminal state as JSON, with every row since the first, so stored escape sequences cannot run on the viewer's terminal.
- `resize` changes the emulator only, not a PTY; use `lc resize` for a live session.
- Stores use SQLite WAL mode with FULL synchronization. New files are created exclusively with private permissions on Unix. Only `init` creates a file, and it never overwrites one.
- Writers hold an exclusive advisory file lease, with sequence checks as a second guard. Failed writes do not publish new terminal state.
- Snapshots are checksummed and verified before the checkpoint commits. Recovery rejects corrupt state, sequence gaps, unknown schemas and incompatible codecs.
- `verify` checks active and archived events and compares each retained snapshot's visible state, formatted modes and styles, and parser continuation against replay from the beginning. Past 50,000 rows it compares the rows both hold, less the oldest 1,000. That comparison is not an exhaustive proof that every terminal feature is preserved.

## Compaction

`lc recording compact` checkpoints current state, then losslessly archives events through the previous checkpoint.

- It keeps the initial snapshot, the two newest checkpoints and the active journal suffix. With only the initial and current snapshots, nothing is archived yet.
- Each archive block holds at most 16 events, gzip-compressed and checksummed. Original event bytes and checksums survive.
- Archiving, source-event deletion and removal of older checkpoints happen in one transaction. History is verified before and after those changes, before commit.
- It returns the number of newly archived events and the cumulative archive sequence. Repeating it with no new checkpoints is safe.
- There is no automatic compaction or history deletion. Full-history verification can take time on large recordings, so compaction is an explicit maintenance operation.
- New recordings use schema version 3 (process metadata and input receipts). Versions 1 and 2 stay readable and writable as offline recordings; explicit compaction upgrades version 1 to version 2 atomically. Live workers always create version 3. Older binaries reject unsupported schemas.
- Compression frees database pages for reuse but does not necessarily shrink the file right away. Raw history stays recoverable independently of the newer snapshots.
