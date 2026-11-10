# CLI

Every command of the `limora` binary: the coordinator and its sessions, direct worker controls, and offline recordings.

- [Sessions and the coordinator](#sessions-and-the-coordinator)
- [Direct worker controls](#direct-worker-controls)
- [Durable recordings](#durable-recordings)
- [Compaction](#compaction)

Examples use `cargo run --`; an installed build runs them as `limora`.

## Sessions and the coordinator

Start the coordinator in one terminal:

```sh
cargo run -- core /tmp/limora-demo
```

In another terminal, create a shell and attach with the `session_id` from its JSON receipt:

```sh
cargo run -- new /tmp/limora-demo -- /bin/sh
cargo run -- sessions /tmp/limora-demo
cargo run -- attach /tmp/limora-demo SESSION_ID
```

Press **Ctrl-]** to detach. Closing a client leaves the worker and shell running. Ended sessions remain readable until you detach.

### Attaching

- `attach ROOT SESSION --json` is a passive JSON observer. It exits after publishing the final recorded state and distinguishes a disconnected worker from a recorded process exit.
- The session selector accepts its stable UUID or directory name. If copied recordings share a UUID, use the directory name; reconnects and controls keep that selector while checking the pinned recording identity.
- One interactive attachment controls input and geometry per session. Reconnection replaces its controller token and stale tokens cannot submit new controls. Other attachments may observe with `--json`.
- Direct worker commands stay available as administrative controls and bypass this ownership policy.
- Input is disabled while disconnected and is never queued or retried. Paste is limited to 4096 bytes, including bracketed-paste delimiters.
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

## Direct worker controls

```sh
limora_live_root="$(mktemp -d)"
cargo run -- start "$limora_live_root/session" -- /bin/sh
printf 'pwd\n' | cargo run -- send "$limora_live_root/session"
cargo run -- status "$limora_live_root/session"
cargo run -- set-size "$limora_live_root/session" --cols 100 --rows 30
cargo run -- show "$limora_live_root/session/session.db"
cargo run -- terminate "$limora_live_root/session"
```

| Command | What it does | Notes |
| --- | --- | --- |
| `start DIR -- CMD` | Creates a private session directory and launches a worker in a separate OS session | Returns after its readiness receipt; the worker outlives the launcher |
| `send DIR` | Sends stdin to the PTY | At most 4096 bytes; records a request ID and delivery receipt |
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
cargo run -- init "$limora_demo_dir/session.db" --cols 80 --rows 24
printf '\033[32mSaved terminal state\033[0m\r\n' |
  cargo run -- record "$limora_demo_dir/session.db"
cargo run -- checkpoint "$limora_demo_dir/session.db"
cargo run -- resize "$limora_demo_dir/session.db" --cols 100 --rows 30
cargo run -- compact "$limora_demo_dir/session.db"
cargo run -- show "$limora_demo_dir/session.db"
cargo run -- verify "$limora_demo_dir/session.db"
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
