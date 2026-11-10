# CLI

Every command of the `lc` binary (the `limora-core` crate): the coordinator and its sessions, direct worker controls, and offline recordings.

- [Sessions and the coordinator](#sessions-and-the-coordinator)
- [Direct worker controls](#direct-worker-controls)
- [Durable recordings](#durable-recordings)
- [Compaction](#compaction)

Examples run an installed `lc`; from a checkout use `cargo run -p limora-core --bin lc --`.

## Sessions and the coordinator

Start the coordinator in one terminal:

```sh
lc core /tmp/limora-demo
```

In another terminal, create a shell and attach with the `session_id` from its JSON receipt:

```sh
lc new /tmp/limora-demo -- /bin/sh
lc sessions /tmp/limora-demo
lc attach /tmp/limora-demo SESSION_ID
```

Press **Ctrl-]** to detach. Closing a client leaves the worker and shell running. Ended sessions remain readable until you detach.

### Attaching

- `attach ROOT SESSION --json` is a passive JSON observer. It exits after publishing the final recorded state and distinguishes a disconnected worker from a recorded process exit.
- The session selector accepts its stable UUID or directory name. If copied recordings share a UUID, use the directory name; reconnects and controls keep that selector while checking the pinned recording identity.
- One interactive attachment controls input and geometry per session. Reconnection replaces its controller token and stale tokens cannot submit new controls. Other attachments may observe with `--json`.
- Direct worker commands stay available as administrative controls and bypass this ownership policy.
- Input is disabled while disconnected. Each paste is one request of at most `max_input` bytes (1 MiB by default), including bracketed-paste delimiters. The worker writes what the PTY accepts and keeps the rest queued until the PTY has accepted nothing of it for 2 seconds, or 30 seconds after it reached the front of the queue; no byte is written twice or resent. The result is `written`, or `partial` with the byte count if the program stopped reading or was too slow for the 30 s cap (`not_written` if none). Later inputs wait behind it in order.
- The CLI renders emulator cells; it does not replay raw program output or terminal effects onto the host terminal. It supports basic keyboard input, colors, Unicode, resizing and bracketed paste. Selection, scrollback navigation and mouse reporting exist only in the desktop window.

### The root

- `core` creates its root if needed. An existing root must be owned by your user with private permissions (normally mode 0700); its parent must already exist.
- The coordinator discovers recordings in immediate child directories, including ones made with `start`. Damaged databases appear with an error in `sessions` and do not hide healthy recordings.
- Worker status probes take at most 100 ms each, with a shared 500 ms budget per listing. A failed or skipped sample returns `connected: false` and a `connection_error`; that does not establish that the process exited. Heartbeats use the same budget, so stopped or busy workers do not force reconnects.
- The coordinator holds a single-instance lock and never replaces a regular file at `core.sock`.

### Restarts and creation

- The coordinator can be killed and restarted with the same root while shells keep running. Attachments reconnect on their own, pin the recording identity and resume after their last fully applied event.
- Initial attachment restores a binary snapshot, including unfinished parser input, then streams committed journal events. Archived events stay available to reconnecting clients. A stalled viewer never blocks the worker's recording.
- `new --request-id UUID` deduplicates creation, including concurrent requests and coordinator restarts. If a response is lost, reuse the same ID. An existing but incomplete directory is reported for inspection and never starts another command.

## Limits

Resource limits come from `ROOT/core.json`, read when `lc core` starts and by the window on launch. Omitted fields keep their default; unknown fields, or values outside their range, stop the coordinator with the file named. The coordinator passes its limits to the workers it starts, so both ends agree.

```json
{ "max_recordings": 4096, "response_frame": 33554432 }
```

| Field | Default | Meaning |
| --- | --- | --- |
| `max_requests` | 256 | Short coordinator requests handled at once; extra connections are closed |
| `max_attached` | 2048 | Attached panes streaming at once |
| `max_recordings` | 4096 | Recordings under one root |
| `viewer_queue_events` | 1024 | Journal events a recording's viewers may trail by before they resume from the journal; each event is at most 64 KiB and shared by all viewers, so the queue is bounded per recording, not per viewer |
| `viewer_queue_bytes` | 16 MiB | Encoded event frames one recording's shared queue retains (at least 1 MiB); a frame is the event's JSON, several times its output bytes. Past it, events are announced without payload and viewers read them from the journal |
| `memory_budget` | 0 | Payload all queues and cached snapshots retain together. 0 is one eighth of system memory, at least 256 MiB; otherwise at least 64 MiB. A snapshot over the budget is served uncached |
| `tail_fallback_ms` | 250 | How long the coordinator waits before reading a recording's journal without a commit hint from its worker (25 to 60000). It only bounds the delay after a lost hint; a worker that sends no hints is polled every 25 ms |
| `parser_threads` | 0 | Terminal-state rebuilds (ANSI/VT replay) run at once; 0 is half the CPUs, at least 2 |
| `request_frame` | 16 MiB | Largest client request frame. A request has 250 ms for its header and first bytes plus 125 ms per MiB it claims (8 MiB/s), so 16 MiB gets 2.25 s; the buffer grows 64 KiB at a time as bytes arrive |
| `response_frame` | 16 MiB | Largest response or update frame |
| `max_snapshot` | 256 MiB | Largest terminal snapshot sent to an attaching pane |
| `worker_frame` | 16 MiB | Largest worker control frame; read with the same deadline as `request_frame` |
| `max_input` | 1 MiB | Largest input or paste per request, 4096 to 16 MiB. JSON writes each byte as up to 4 characters, so `request_frame` and `worker_frame` must be at least `4 * max_input + 1024`; the file is refused otherwise |
| `worker_config` | 64 KiB | Serialized command and directory a worker may be started with |
| `max_replies` | 1 MiB | Terminal replies a worker queues for the program |

Limits that change what a recording means (terminal size, image storage, output event size) are fixed in the engine and not configurable. `lc sessions`, `new` and `attach` read the same file from their root, so a custom frame size applies to both ends.

## Direct worker controls

```sh
limora_live_root="$(mktemp -d)"
lc start "$limora_live_root/session" -- /bin/sh
printf 'pwd\n' | lc send "$limora_live_root/session"
lc status "$limora_live_root/session"
lc set-size "$limora_live_root/session" --cols 100 --rows 30
lc show "$limora_live_root/session/session.db"
lc terminate "$limora_live_root/session"
```

| Command | What it does | Notes |
| --- | --- | --- |
| `start DIR -- CMD` | Creates a private session directory and launches a worker in a separate OS session | Returns after its readiness receipt; the worker outlives the launcher |
| `send DIR` | Sends stdin to the PTY | At most `max_input` bytes; records a request ID and delivery receipt; waits until the PTY has accepted nothing for 2 s, at most 30 s per input (the command allows 40 s) |
| `input-receipt DIR UUID` | Shows a delivery receipt | For inspecting a send after a lost response |
| `status DIR` | Shows the worker and recording state | Separates a connected worker from a recovered recording |
| `set-size DIR --cols N --rows N` | Records the emulator resize and syncs the kernel PTY | Pending kernel changes stay visible in status |
| `show DB` | Prints recovered terminal state as JSON | Works during recording |
| `terminate DIR` | Kills the foreground process group and the original child group | Daemonized or unrelated processes are out of scope |

### Behavior

- `start` passes `--cwd`, `--cols` and `--rows` before `--`; arguments after `--` go straight to the program. With no command it uses `$SHELL`, falling back to `/bin/sh`. Existing session directories are never overwritten or restarted.
- The directory holds `session.db`, `worker.sock` and `worker.log`. Its parent must exist and its socket path must fit the Unix socket length limit. The control protocol caps serialized command and directory configuration at 8 KiB.
- `send` reports delivery explicitly, including partial and uncertain delivery. `written` means the PTY accepted the bytes, not that the program processed them. Use `--request-id UUID` to choose an ID; reusing one returns its existing receipt without resending. No input is retried, including after a worker crash.
- Terminal-generated column changes also reach the PTY. Query replies are sent only after the corresponding output commits. Size queries use current geometry at startup, after recovery and within batches that contain terminal-driven column changes. Clipboard writes get permission errors where the protocol supports acknowledgements; notifications stay disabled.
- Persisted `last_process` information in `status` is historical evidence, not a liveness check. If a worker disappears, process liveness is reported as unknown. Read-only inspection never restarts a command.
- Normal completion saves a final checkpoint and exit details. The original leader stays waitable until the session finishes, which keeps a safe group identity even when descendants hold the PTY open after it exits.
- A writer lease stops offline mutation or a competing worker from interleaving events with the live owner. `show` and `verify` work during recording; offline recording, resizing, checkpointing and compaction need the lease, so run them after the worker exits.
- Live storage failures pause consumption of new PTY output, keep the pending batch, and expose the error through `status`. Fixing storage resumes the batch without duplicating it. Termination stays available while paused.
- Final checkpoint and exit-metadata failures also pause and retry. The worker stays connected, keeps the observed exit code and publishes `exited` only after the final writes succeed; an already saved checkpoint is not written again.

## Durable recordings

```sh
limora_demo_dir="$(mktemp -d)"
lc init "$limora_demo_dir/session.db" --cols 80 --rows 24
printf '\033[32mSaved terminal state\033[0m\r\n' |
  lc record "$limora_demo_dir/session.db"
lc checkpoint "$limora_demo_dir/session.db"
lc resize "$limora_demo_dir/session.db" --cols 100 --rows 30
lc compact "$limora_demo_dir/session.db"
lc show "$limora_demo_dir/session.db"
lc verify "$limora_demo_dir/session.db"
```

- `record` reads raw output bytes from stdin. Each JSON receipt is flushed only after its SQLite transaction commits and the emulator applies the event.
- `show` recovers terminal state as JSON, so stored escape sequences cannot run on the viewer's terminal.
- `resize` changes the emulator only, not a PTY.
- Stores use SQLite WAL mode with FULL synchronization. New database files are created exclusively with private permissions on Unix. Read and record commands never create a missing database, and `init` never overwrites an existing file.
- Writers hold an exclusive advisory file lease, with sequence checks as a second guard. Failed writes do not publish new terminal state.
- Snapshots are checksummed and verified before the checkpoint commits. Recovery rejects corrupt state, sequence gaps, unknown schemas and incompatible codecs.
- `verify` checks active and archived events and compares each retained snapshot's visible state, formatted modes and styles, and parser continuation against replay from the beginning. That comparison is not an exhaustive proof that every terminal feature is preserved.

## Compaction

`compact` checkpoints current state, then losslessly archives events through the previous checkpoint.

- It keeps the initial snapshot, the two newest checkpoints and the active journal suffix. With only the initial and current snapshots, nothing is archived yet.
- Each archive block holds at most 16 events, gzip-compressed and checksummed. Original event bytes and checksums survive.
- Archiving, source-event deletion and removal of older checkpoints happen in one transaction. History is verified before and after those changes, before commit.
- The command returns the number of newly archived events and the cumulative archive sequence. Repeating it with no new checkpoints is safe.
- There is no automatic compaction or history deletion. Full-history verification can take time on large recordings, so compaction is an explicit maintenance operation.
- New recordings use schema version 3 (process metadata and input receipts). Versions 1 and 2 stay readable and writable as offline recordings; explicit compaction upgrades version 1 to version 2 atomically. Live workers always create version 3. Older binaries reject unsupported schemas.
- Compression frees database pages for reuse but does not necessarily shrink the file right away. Raw history stays recoverable independently of the newer snapshots.
