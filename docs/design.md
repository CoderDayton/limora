# Design

How Limora keeps terminal state durable, and the limits that follow from those choices.

- [Workers own the shells](#workers-own-the-shells)
- [A restartable coordinator](#a-restartable-coordinator)
- [One controller per session](#one-controller-per-session)
- [SQLite recordings](#sqlite-recordings)
- [Snapshots pin the engine](#snapshots-pin-the-engine)
- [Lossless compaction](#lossless-compaction)
- [Input is never retried](#input-is-never-retried)
- [The window never touches the engine](#the-window-never-touches-the-engine)
- [Coming back after a reboot](#coming-back-after-a-reboot)
- [Invariants](#invariants)
- [Limits](#limits)
- [Out of scope](#out-of-scope)

## Workers own the shells

Each session is a detached Unix PTY worker started in its own OS session. The worker owns the PTY and the recording and saves output with no viewer attached, so closing a client, the coordinator or the launcher never stops the shell. The worker answers on `worker.sock` and logs to `worker.log` in the session directory.

A worker whose `session.db` is deleted ends its program, as `end` does, and exits within a second: with the recording gone, nothing can attach to the session, read its history or revive it. The worker checks the link count of the recording it holds open, so moving the folder or trashing it, which keeps the file, leaves the session running.

A release core moves itself into its own systemd user scope, `limora-core-<pid>.scope`, when it starts, and each worker moves into one of its own, `limora-session-<pid>.scope` (the worker's pid), before it starts the program. Without this the core and every session would sit in the unit of whatever started the core (a terminal app, the window), counted in that unit's memory and ended if it is killed. A scope per session also matters under memory pressure: systemd-oomd ends a whole unit, so it ends only the session using the memory instead of all of them. Moving costs about 5 ms when a session starts. Without a systemd user bus the core and its workers stay where they started. Debug builds stay put, so a test run keeps its own limits.

## A restartable coordinator

The coordinator discovers recordings and brokers attachments; it holds no terminal state that a recording cannot rebuild. It can be killed and restarted on the same root while shells keep running. Attachments pin the recording identity and resume after their last fully applied event, so a restart costs a reconnect, not a restart of the program. A single-instance lock prevents two coordinators on one root. A core whose `core.sock` is removed or replaced exits within about 2 s: no client can reach it any more, and its lock would keep a new core from starting.

## One controller per session

One interactive attachment controls input and geometry; a second one is refused while the first is connected. Reconnection replaces its controller token and stale tokens cannot submit controls, which prevents a delayed client from typing into a session that moved on. Observers attach with `--json`. Direct worker commands bypass this policy on purpose, as administrative controls.

## SQLite recordings

State lives in one SQLite database per session (WAL mode, FULL synchronization). An event is acknowledged only after its transaction commits and the emulator applies it, so a receipt never describes state that a crash could lose. Writers take an exclusive advisory lease, with sequence checks as a second guard, so an offline tool cannot interleave with a live worker. If storage fails, the worker pauses consumption of PTY output and keeps the pending batch instead of dropping it; fixing storage resumes it without duplicates.

## Snapshots pin the engine

Terminal state is restored from binary snapshots of the pinned Ghostty engine. The lockfile pins that snapshot implementation. Session stores record its source commit and the adapter version, and an incompatible codec is rejected rather than opened with unverified semantics. Snapshots are checksummed and verified before a checkpoint commits. Initial attachment restores a snapshot, including unfinished parser input, then streams committed journal events.

## Lossless compaction

`compact` checkpoints, then archives older events in gzip blocks of at most 16, each checksummed, with original bytes and checksums preserved. It keeps the initial snapshot, the two newest checkpoints and the active journal suffix. Archiving, deletion and removal of old checkpoints share one transaction, and history is verified before and after, so a crash mid-compaction leaves the previous state intact. Raw history stays recoverable independently of the newer snapshots.

## Input is never retried

Input is recorded with a request ID and delivery receipt and never retried, including after a worker crash. `written` means the PTY accepted bytes, not that the program processed them; partial and uncertain delivery are reported. Retrying a keystroke into a shell can run a command twice, so the system reports uncertainty instead.

## The window never touches the engine

Each attached pane has a mirror thread (`client.rs`) that owns its terminal engine. It applies the stream, encodes keys, pastes and mouse reports against the engine's modes, scrolls, captures frames, reads Kitty images and compresses cold scrollback. Ghostty's handles are tied to the thread that made them, so the engine is created there and reached only through a queue.

The UI thread does two things with it: it swaps in the newest published `View` (frame, title, directory, size, mouse and scroll state, images, phase) under a mutex held for a pointer copy, and it queues closures for the mirror. Queued work runs before the next stream event, so a burst of output delays a keystroke by one event at most. While output streams, frames are captured at most every 8 ms; an idle screen publishes as soon as its output stops. Hyperlinks ride in the frame's cells, so hovering reads no engine either. Closing a pane sends a stop and returns; the mirror detaches on its own thread.

Programs' questions are answered by the worker, not the window, so they get an answer with no window open. The worker therefore has to be told the window's colours: the mirror sends them (`Ground`: text and background) on a change, and the window saves them in `ROOT/ground.json`, which a new worker reads before it starts the program. A worker from an older build refuses the request and keeps its built-in dark colours.

The cost is that every pane with output captures frames, shown or hidden, and that input encodes against the engine as it is when the mirror reaches it rather than as last painted.

A new frame redraws only its own pane. The window keeps its own copies of what it shows about each terminal (focus, agent status), so a terminal frame does not rebuild the sidebar, Files panel or tabs. Within the pane, each row's backgrounds and shaped text are kept between frames and rebuilt only when the row's cells change. An unchanged row comes from the core as the same `Arc`, so checking for a change is a pointer comparison. Rows under the selection or a solid cursor are always rebuilt. Figures are in [Performance](performance.md#window-frame-cost).

## Coming back after a reboot

A reboot kills every worker and program, and nothing can bring the processes themselves back: freezing and thawing them (CRIU) needs root, cannot restore an agent's open connections and does not survive a kernel change. So a lost session is revived as a new one that continues it.

The new recording's first snapshot is the old one's terminal state, so history carries over without replaying it. It runs a shell in the folder the resumed agent reported, else the one the old shell was last in, and keeps the old session's starting folder, which is what places it in a space. The old recording is marked `replaced` with the new one's name. The new id is derived from the old (UUIDv5), so asking twice gives the same session, and taking the old recording's writer lease proves its worker is gone. Revives of different sessions run side by side; only a repeat of the same one waits.

An agent is resumed by its exact conversation id, never by "the latest in this folder", which reopens the wrong conversation as soon as two agents share a folder. A running agent exposes no id in its environment or open files, so the id is reported: every program sees `LIMORA_SESSION`, and a session hook or plugin in the agent's own settings writes the id there. The worker accepts a report only from the program in front or its direct child, which leaves out subagents and nested agents, and it records which program is in front, which is what tells an agent that was running from one that had been quit. The resume command is typed into the shell rather than run in its place, so quitting the agent leaves a prompt, and it is typed only once the shell reads a command line.

Other programs run again only when the user listed them, since starting a server or a build nobody asked for can do harm. The list is the core's (`ROOT/restore.json`), so it works with no window. The worker records the command line of the program in front, both as it started and as it is now, because `npm` and others rewrite theirs. A pipeline or a redirection cannot be rebuilt from its processes, so it gets a note instead of a command. A listed command is typed into the shell like an agent's, and the core types what the list says, not what it saw: variables set for the command are not recorded.

Workers stay one per session. One process for all of them would save about 1 to 3 MiB a session (a worker's own memory is 0.2 to 2.6 MiB) and make every shell die with it.

The cost is that Limora edits other programs' settings files. It adds only its own entries, to the session-start and prompt events only, and takes them out again when the setting is turned off ([Desktop](desktop.md#coming-back-after-a-restart)).

## Invariants

- A receipt is flushed only after its transaction commits and the emulator applies the event.
- Failed writes do not publish new terminal state.
- Recovery rejects corrupt state, sequence gaps, unknown schemas and incompatible codecs.
- Stored escape sequences are never executed on a viewer's terminal; `show` emits JSON.
- Offline recovery discards all terminal effects. Live execution forwards PTY replies with bounded buffering but the worker does not provide clipboard or notifications; the window carries those out for its open panes, from live output only.
- A recovered read snapshot keeps terminal state and lifecycle metadata from the same SQLite transaction.

## Limits

- The coordinator caps concurrent requests, attached panes, recordings per root, frame sizes and attachment snapshots. The defaults and `ROOT/core.json` overrides are in the [CLI reference](cli.md#limits); a larger terminal snapshot fails explicitly. Slow connections time out and reconnect from applied state. These are bounds, not performance or resource-isolation guarantees, and the coordinator serves connections as tokio tasks. Viewers of one recording share a single journal tailer and a bounded broadcast queue (`viewer_queue_events`); a viewer that trails past it resumes from the journal, so a stalled pane costs no extra memory. A ring cannot evict by size, so the tailer also counts the payload the ring retains: past `viewer_queue_bytes` for one recording, or `memory_budget` across all recordings and cached snapshots, it publishes an event without payload (`Advance`) and viewers read it from the journal. A stopped tailer returns its bytes. The tailer does not poll a recording whose worker hints: after each commit the worker sends a datagram naming its recording to `ROOT/notify.sock`, and the tailer reads the journal on it. The hint carries no data and may be lost; the journal stays the source of truth, and a timed read (`tail_fallback_ms`, and every heartbeat) covers a lost hint. A worker that never hints, such as one from an older build, is polled every 25 ms. Terminal-state rebuilds run on the blocking pool, at most `parser_threads` at once, and a rebuilt snapshot is reused for two seconds. The worker is a three-stage pipeline: a reader thread polls the PTY, sends output that follows 10 ms of quiet at once, otherwise merges what arrives within 10 ms into one chunk of at most 64 KiB, and queues up to 8 chunks (a full queue blocks it, which slows the program instead of growing memory), a control thread accepts connections and hands requests to the owner through a queue of 16 (a full queue answers "busy"), and the owner thread alone holds the recording and applies output, serving all pending requests before each chunk. The owner sleeps on a wake token that the reader and control threads send after queueing, so an idle worker answers a request without waiting out its 10 ms housekeeping tick. Control connections are served on at most 8 short-lived threads, with a deadline on reading each request (250 ms plus 125 ms per MiB) and on waiting for the owner's answer (10 s, or 35 s for input). Measured effects are in [Performance](performance.md).
- Input is capped at `max_input` (1 MiB) per request. The owner writes what the PTY accepts at once and queues the rest with the request's reply, polling every millisecond while input is pending. An input expires when the PTY has accepted no byte of it for 2 s, or 30 s after it reached the front of the queue, whichever comes first; the clock of an input behind another starts when it reaches the front, so a program that reads a large paste steadily is not cut off. Each byte is written once and later inputs wait behind it. The durable receipt is recorded `uncertain` before the first write and settles to `written`, `partial` or `not_written` when the queue empties or the input expires, so a crash mid-delivery never claims `written`. Queued bytes are capped at `max_input`; more is refused unwritten. Terminal replies to the program are held back while input is pending, so they cannot land inside a paste.
- Terminal dimensions reserve at least 132 columns within the 1,000,000-cell limit, including for narrow grids. That caps height at 7,575 rows so output can switch between the legacy 80- and 132-column modes.
- Memory use grows with scrollback; disk-backed paging and retention are pending. The worker compresses cold scrollback pages with ghostty's `Terminal::compress` every 4 MiB of applied output and after 2 s idle; this changes storage only ([Performance](performance.md#worker-memory-after-a-burst)). The window's replica engine does the same on its mirror thread, within a 1 ms budget per tick ([Performance](performance.md#window-replica-memory)). Scrollback is not pre-allocated: the pinned ghostty-vt 0.9.0 exposes only `set_scrollback_max_bytes` and `set_scrollback_max_lines` and no capacity reservation, so the worker reserves only its read buffer and reply queue.
- Snapshots require the pinned engine, so a recording made with another engine version is refused and listed as `broken`; its file is left as it is. A migration or legacy-decoder path is pending.
- Worker survival is tested across launcher exit. A worker's death or a reboot preserves committed history, not the running program; a revive then starts a shell and resumes a known agent's conversation or runs a listed command again from its start, and nothing else. Revival is tested with a stand-in agent and checked by hand against Claude Code, Codex, OpenCode and omp.
- Forced-termination tests establish process-crash behavior, not power-loss safety.
- Recovery is tested for the listed fixtures. Full graphics, glyph and terminal feature compatibility remains to be established before a release claim.
- Linux is the tested platform.

## Out of scope

- Re-running a program after the worker or machine dies, other than a shell, a known coding agent's conversation and a listed command.
- Automatic compaction or history deletion.
- Replaying raw program output or terminal effects onto the host terminal.
- Clipboard and notification effects from recorded or replayed sessions.
