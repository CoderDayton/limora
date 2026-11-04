# Limora

A desktop workspace for terminals and coding agents, starting with a core focused
on durable terminal state.

The current build has a **headless core and interactive CLI** with detached Unix
PTY workers, a restartable coordinator, durable recordings, binary snapshots, and
lossless history compaction. It can run shells and commands, attach to their live
terminal state, and reconnect without restarting them. The desktop is still
planned. Linux is the tested platform.

## Build

- Rust 1.96 or newer.
- Zig 0.17.x, available as `zig` or through the `ZIG` environment variable.
- A C compiler for bundled SQLite.
- Network access for the first build: the Ghostty binding downloads its pinned,
  checksum-verified source and Zig fetches its build dependencies.

```sh
cargo build --locked
cargo run -- --help
```

The lockfile pins the Ghostty snapshot implementation. Session stores record its
source commit and our adapter version; incompatible codecs are rejected instead
of opening old state with unverified semantics.

## Create and attach to a session

Start the coordinator in one terminal:

```sh
cargo run -- core /tmp/limora-demo
```

In another terminal, create a shell and attach using the `session_id` from its
JSON receipt:

```sh
cargo run -- new /tmp/limora-demo -- /bin/sh
cargo run -- sessions /tmp/limora-demo
cargo run -- attach /tmp/limora-demo SESSION_ID
```

Press **Ctrl-]** to detach. Closing a client leaves the worker and shell running.
Ended sessions remain readable until you detach. Use `attach ROOT SESSION --json`
for a passive JSON observer that exits after publishing the final recorded state;
it also distinguishes a disconnected worker from a recorded process exit.
The session selector accepts its stable UUID or directory name. If copied
recordings share a UUID, use the directory name; reconnects and controls retain
that selector while checking the pinned recording identity.

`core` creates its root if needed. An existing root must be owned by your user
with private permissions (normally mode 0700); its parent must already exist.
The coordinator discovers recordings in immediate child directories, including
those created with the direct `start` command below. Damaged databases appear
with an error in `sessions` and do not hide healthy recordings.
Worker status probes take at most 100 ms each, with a shared 500 ms budget per
listing. A failed or skipped sample returns `connected: false` and a
`connection_error`; it does not establish that the process has exited. Heartbeats
use the same short probe budget so stopped or busy workers do not force reconnects.

The coordinator can be killed and restarted with the same root while shells keep
running. Attachments reconnect automatically, pin the recording identity, and
resume after their last fully applied event. Initial attachment restores a binary
snapshot, including unfinished parser input, then streams committed journal events.
Archived events remain available to reconnecting clients. A stalled viewer never
blocks the worker's recording. The CLI renders emulator cells; it does not replay
raw program output or terminal effects onto the host terminal.

One interactive attachment controls input and geometry per session. Reconnection
replaces its controller token; stale tokens cannot submit new controls. Other
attachments may observe with `--json`. Direct worker commands remain available as
administrative controls and bypass this coordinator ownership policy. Input is
disabled while disconnected and is never queued or automatically retried. Paste
is limited to 4096 bytes, including bracketed-paste delimiters.

`new --request-id UUID` deduplicates creation, including concurrent requests and
coordinator restarts. If a response is lost, reuse the same ID. An existing but
incomplete directory is reported for inspection and never starts another command.
The coordinator holds a single-instance lock and never replaces a regular file
at `core.sock`.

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

`start` creates a new private session directory, launches a worker in a separate
OS session, and returns after its readiness receipt. The worker outlives the
launcher, owns the PTY and recording, and saves output without a viewer. Pass
`--cwd`, `--cols`, and `--rows` before `--`; command arguments after `--` are passed
directly to the program. Omitting the command uses `$SHELL`, falling back to
`/bin/sh`. Existing session directories are never overwritten or restarted.

The directory contains `session.db`, `worker.sock`, and `worker.log`. Its parent
must exist, and its socket path must fit the Unix socket length limit. The current
control protocol caps serialized command/directory configuration at 8 KiB.

`send` accepts at most 4096 stdin bytes. It records a request ID and delivery
receipt without retaining the raw input separately. `written` means the PTY
accepted the bytes, not that the program processed them. Partial and uncertain
delivery are reported explicitly. Use `--request-id UUID` to choose an ID, and
`input-receipt SESSION_DIRECTORY UUID` to inspect it after a lost response.
Reusing an ID returns its existing receipt without resending bytes. No input is
automatically retried, including after a worker crash.

`set-size` records the emulator resize and synchronizes the kernel PTY; pending
kernel changes remain visible in status. Terminal-generated column changes also
reach the PTY. Query replies are sent only after the corresponding output commits.
Size queries use current geometry at startup, after recovery, and within batches
containing terminal-driven column changes. Clipboard writes receive permission
errors where the protocol supports acknowledgements; notifications remain disabled.

`status` distinguishes a connected worker from a recovered recording. Persisted
`last_process` information is historical evidence, not a liveness check. If a
worker disappears, process liveness is reported as unknown. Read-only inspection
never restarts a command. Normal completion saves a final checkpoint and exit
details. `terminate` explicitly kills the session's foreground process group and
its original child group; unrelated or daemonized processes are outside this scope.
The original leader remains waitable until the session finishes, retaining a safe
group identity even when descendants keep the PTY open after the leader exits.

A writer lease prevents offline mutation or a competing worker from interleaving
events with the live owner. `show` and `verify` remain available during recording.
Offline recording, resizing, checkpointing, and compaction require that lease,
so use them after the worker exits. Live storage failures pause consumption of
new PTY output, retain the pending batch, and expose the error through `status`.
Fixing storage resumes the batch without duplicating it. Explicit termination
remains available while paused.
Final checkpoint and exit-metadata failures also pause and retry. The worker stays
connected, preserves the observed exit code, and publishes `exited` only after the
final writes succeed; an already saved checkpoint does not need to be written again.

## Try a durable recording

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

`record` reads raw output bytes from stdin. Each JSON receipt is flushed only
after its SQLite transaction commits and the emulator applies the event. `show`
recovers terminal state as JSON so stored escape sequences cannot execute on
the viewer's terminal. `resize` currently changes the emulator only, not a PTY.

Stores use SQLite WAL mode with FULL synchronization. New database files are
created exclusively with private permissions on Unix. A missing database is never
created by read or recording commands. Existing files are never overwritten by
`init`. Writers hold an exclusive advisory file lease, with sequence checks as a
second guard. Failed writes do not publish new terminal state.

Snapshots are checksummed and verified before checkpoint commit. Recovery rejects
corrupt state, sequence gaps, unknown schemas, and incompatible codecs. `verify`
checks active and archived events and compares each retained snapshot's visible
state, formatted modes/styles, and parser continuation against replay from the
beginning. This comparison is not an exhaustive proof that every terminal feature
is preserved.

## Compact a recording

`compact` checkpoints current state, then losslessly archives events through the
previous checkpoint. It retains the initial snapshot, the two newest checkpoints,
and the active journal suffix. With only the initial and current snapshots, no
events are archived yet. Each archive block contains at most 16 events, compressed
with gzip and protected by a checksum; original event bytes and checksums survive.
There is no automatic compaction or history deletion.

Archiving, source-event deletion, and removal of older checkpoints occur in one
transaction. History is verified before and after those changes, before commit.
The command returns the number of newly archived events and the cumulative archive
sequence. Repeating it without new checkpoints is safe. Full-history verification
can take time on large recordings; compaction is an explicit maintenance operation.

New recordings use schema version 3 for process metadata and input receipts.
Version 1 and 2 recordings remain readable and writable as offline recordings;
explicit compaction upgrades version 1 to version 2 atomically. Live workers
always create new version 3 recordings. Older binaries reject unsupported schemas.

Compression frees database pages for reuse, but does not necessarily reduce the
database file's size immediately. Raw history remains recoverable independently
of the newer snapshots. Disk-backed scrollback paging is still pending.

## Checks

```sh
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

With `cgs`, the equivalent shortcuts are `cgs fmt-check`, `cgs lint`, and
`cgs test`. Use `cgs test-core`, `cgs test-recovery`, `cgs test-worker`, or
`cgs test-coordinator` for focused suites.
Run `cgs hooks-install` after cloning to install the Lefthook checks.

Recovery tests cover every byte boundary in a fixture containing Unicode, escape
sequences, titles, hyperlinks, saved cursors, modes, and alternate screens. Other
tests cover scrollback and resizing, damaged storage, stale writers, rejected
writes, SQLite full errors, and forced termination around transaction boundaries.
Compaction tests also reconstruct state entirely from archives, complete partial
Unicode and escape sequences, and kill the process during compaction and schema
upgrade. The two ignored crash-fixture tests are launched explicitly by their
parent tests; they are not missing recovery checks.

Worker integration tests cover launcher independence, working directories, input
receipt deduplication and ambiguous delivery, live and output-driven resizing,
query replies, termination, storage pauses, malformed/slow clients, failed spawn,
and recovery after killing the worker. A recovered read snapshot keeps terminal
state and lifecycle metadata from the same SQLite transaction.
Regressions cover termination after the original leader exits, retrying each final
persistence stage, same-batch geometry queries, and clipboard denial responses.

Coordinator tests cover duplicate and concurrent starts, coordinator replacement,
partial parser restoration, archived update replay, slow viewers, controller
handover and immediate detach, directory-selected reconnection with duplicate
UUIDs, stopped workers and status deadlines, damaged recordings, private roots,
and preservation of files at the socket path. Replica tests reject sequence gaps,
identity changes, corrupt or incomplete snapshots, and invalid stream boundaries.

## Current limits

- The native desktop is pending. The CLI view supports basic keyboard input,
  colors, Unicode, resizing, and bracketed paste. Selection, scrollback navigation,
  mouse reporting, IME integration, graphics, and complete text styling are pending.
- The coordinator caps concurrent connections at 16 and recordings per root at
  256. Requests are limited to 32 KiB, response/update frames to 512 KiB, and
  attachment snapshots to 64 MiB. A larger terminal snapshot fails explicitly.
  Slow connections time out and reconnect from applied state. These bounds are
  prototype limits, not performance or resource-isolation guarantees.
- Worker survival is tested across launcher exit, not worker death or reboot.
  Those failures preserve committed history, not the running program.
- Forced-termination tests establish process-crash behavior, not power-loss safety.
- Memory use grows with scrollback; disk-backed paging and retention are pending.
- Terminal dimensions reserve at least 132 columns within the 1,000,000-cell
  limit, including for narrow grids. This caps height at 7,575 rows so terminal
  output can safely switch between the legacy 80- and 132-column modes.
- Snapshots require the pinned engine. A migration/legacy-decoder path is pending.
- Recovery is tested for the listed fixtures; full graphics, glyph, and terminal
  feature compatibility remains to be established before a release claim.
- Offline recovery discards all terminal effects. Live execution forwards PTY
  replies, with bounded buffering, but does not provide clipboard or notifications.

The implementation plans live in `docs/plans/`. Next is the native terminal view
using the shared attachment protocol, followed by workspaces and saved layouts.
