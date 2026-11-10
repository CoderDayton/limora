# Design

How Limora keeps terminal state durable, and the limits that follow from those choices.

- [Workers own the shells](#workers-own-the-shells)
- [A restartable coordinator](#a-restartable-coordinator)
- [One controller per session](#one-controller-per-session)
- [SQLite recordings](#sqlite-recordings)
- [Snapshots pin the engine](#snapshots-pin-the-engine)
- [Lossless compaction](#lossless-compaction)
- [Input is never retried](#input-is-never-retried)
- [Invariants](#invariants)
- [Limits](#limits)
- [Out of scope](#out-of-scope)

## Workers own the shells

Each session is a detached Unix PTY worker started in its own OS session. The worker owns the PTY and the recording and saves output with no viewer attached, so closing a client, the coordinator or the launcher never stops the shell. The worker answers on `worker.sock` and logs to `worker.log` in the session directory.

## A restartable coordinator

The coordinator discovers recordings and brokers attachments; it holds no terminal state that a recording cannot rebuild. It can be killed and restarted on the same root while shells keep running. Attachments pin the recording identity and resume after their last fully applied event, so a restart costs a reconnect, not a restart of the program. A single-instance lock prevents two coordinators on one root.

## One controller per session

One interactive attachment controls input and geometry. Reconnection replaces its controller token and stale tokens cannot submit controls, which prevents a delayed client from typing into a session that moved on. Observers attach with `--json`. Direct worker commands bypass this policy on purpose, as administrative controls.

## SQLite recordings

State lives in one SQLite database per session (WAL mode, FULL synchronization). An event is acknowledged only after its transaction commits and the emulator applies it, so a receipt never describes state that a crash could lose. Writers take an exclusive advisory lease, with sequence checks as a second guard, so an offline tool cannot interleave with a live worker. If storage fails, the worker pauses consumption of PTY output and keeps the pending batch instead of dropping it; fixing storage resumes it without duplicates.

## Snapshots pin the engine

Terminal state is restored from binary snapshots of the pinned Ghostty engine. The lockfile pins that snapshot implementation. Session stores record its source commit and the adapter version, and an incompatible codec is rejected rather than opened with unverified semantics. Snapshots are checksummed and verified before a checkpoint commits. Initial attachment restores a snapshot, including unfinished parser input, then streams committed journal events.

## Lossless compaction

`compact` checkpoints, then archives older events in gzip blocks of at most 16, each checksummed, with original bytes and checksums preserved. It keeps the initial snapshot, the two newest checkpoints and the active journal suffix. Archiving, deletion and removal of old checkpoints share one transaction, and history is verified before and after, so a crash mid-compaction leaves the previous state intact. Raw history stays recoverable independently of the newer snapshots.

## Input is never retried

Input is recorded with a request ID and delivery receipt and never retried, including after a worker crash. `written` means the PTY accepted bytes, not that the program processed them; partial and uncertain delivery are reported. Retrying a keystroke into a shell can run a command twice, so the system reports uncertainty instead.

## Invariants

- A receipt is flushed only after its transaction commits and the emulator applies the event.
- Failed writes do not publish new terminal state.
- Recovery rejects corrupt state, sequence gaps, unknown schemas and incompatible codecs.
- Stored escape sequences are never executed on a viewer's terminal; `show` emits JSON.
- Offline recovery discards all terminal effects. Live execution forwards PTY replies with bounded buffering but does not provide clipboard or notifications.
- A recovered read snapshot keeps terminal state and lifecycle metadata from the same SQLite transaction.

## Limits

- The coordinator caps concurrent connections at 16 and recordings per root at 256. Requests are limited to 32 KiB, response and update frames to 512 KiB, and attachment snapshots to 64 MiB; a larger terminal snapshot fails explicitly. Slow connections time out and reconnect from applied state. These are prototype bounds, not performance or resource-isolation guarantees.
- Terminal dimensions reserve at least 132 columns within the 1,000,000-cell limit, including for narrow grids. That caps height at 7,575 rows so output can switch between the legacy 80- and 132-column modes.
- Memory use grows with scrollback; disk-backed paging and retention are pending.
- Snapshots require the pinned engine. A migration or legacy-decoder path is pending.
- Worker survival is tested across launcher exit, not worker death or reboot; those failures preserve committed history, not the running program.
- Forced-termination tests establish process-crash behavior, not power-loss safety.
- Recovery is tested for the listed fixtures. Full graphics, glyph and terminal feature compatibility remains to be established before a release claim.
- Linux is the tested platform.

## Out of scope

- Restarting a program after the worker or machine dies.
- Automatic compaction or history deletion.
- Replaying raw program output or terminal effects onto the host terminal.
- Clipboard and notification effects from recorded or replayed sessions.
