# Limora

An Agentic Development Environment (ADE): a desktop workspace for terminals and
coding agents, starting with a core focused on durable terminal state.

The current build has a **headless core and interactive CLI** with detached Unix
PTY workers, a restartable coordinator, durable recordings, binary snapshots, and
lossless history compaction. It can run shells and commands, attach to their live
terminal state, and reconnect without restarting them. An optional native terminal
window (GPUI) attaches to the same sessions; the workspace desktop is still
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

The desktop app is the default build and needs GPUI's Linux system libraries
(see Zed's Linux build documentation). The core and CLI alone, without GPUI,
build with `--no-default-features`:

```sh
cargo build --locked                         # desktop app
cargo build --locked --no-default-features   # core and CLI only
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

## Desktop window

```sh
limora .
```

`limora FOLDER` saves the folder as a space and shows it: the shell last used
there if it still runs, else a new `$SHELL`. There is one window per root;
when it is open it takes the folder and comes forward, otherwise a window
opens detached, so the terminal gets its prompt back. The root is
`$XDG_DATA_HOME/limora` (else `~/.local/share/limora`, created mode 0700); a
core starts there when none is running, and the window keeps its tabs,
splits, panel sizes and position in its `state.json`. A name that matches a
subcommand is read as the subcommand; write `./core` for a folder called
`core`.

To keep the core running from login, and to put Limora in the app launcher
with its icon:

```sh
cargo install --locked --path .
mkdir -p ~/.config/systemd/user ~/.local/share/applications ~/.local/share/icons
cp assets/limora-core.service ~/.config/systemd/user/
systemctl --user enable --now limora-core
cp assets/limora.desktop ~/.local/share/applications/
cp -r assets/icons/hicolor ~/.local/share/icons/
```

The service stops only the core (`KillMode=process`), so shells keep running
across restarts. The launcher opens your home folder. App icons for macOS
(`.icns`) and Windows (`.ico`) are in `assets/icons/`.

The window is three cards (the sidebar, the terminal, and Files) above a status
bar fixed along the bottom edge.

- **Spaces** are folders saved in `ROOT/spaces.json`, listed in the order they
  were added with a count of live sessions. A session belongs to the deepest
  space it started in; a running session started outside every space saves its
  git project (or folder) as a new space. Clicking a space opens its newest
  running session, or its empty pane when nothing runs there; Files then shows
  the space's folder. The focused space opens as a card: its branch and the
  lines changed since the last commit, new unignored files included
  (`+443 −124`, or its folder outside git), and its sessions; `Ctrl+Shift+T`
  starts a new one there. Each session shows its program's icon (coding
  agents such as `claude` or `codex` and shells such as `zsh` or `fish`, a
  terminal for anything else, read from the program in front, so `claude`
  inside a shell counts), a state light, where it is,
  its age, and the number of the tab that holds it. A session in no tab is
  dimmed and has no number; clicking it opens it in a new tab. Hovering a
  session shows `×`, which ends it. Other spaces are one-line rows with their running count. The `+`
  beside SPACES opens the "Add a space" dialog, whose Browse folder (Enter) opens the system folder picker
  and focuses the new space; cloning and new projects are not built yet.
  Drag a space to reorder it: an expanded space collapses while dragged, a
  line marks where it lands, and the order is saved. Hovering a space shows
  `⋯` (right-click works too) for Rename, Copy path, Open in file manager,
  Move up, Move down, and Remove space. Double-clicking a space also renames it (a second click that lands on
  another row after the list moves does nothing); an empty name
  restores the folder's. Removing asks first, ends the space's running
  sessions, and leaves the folder on disk; sessions that started before the
  removal never bring the space back. Fields in `spaces.json` this build does
  not know are kept, so newer per-space settings survive an older build. The
  Agents row counts sessions whose agent reports status (see Agent status).
- **Tabs** each hold one or more panes, one session per pane. Every running
  session gets a tab of its own unless its pane was closed. A tab shows a
  small glyph of its layout with the focused pane filled, the focused pane's
  name (a custom name, else the title the program set, paths skipped, else
  the program), and how many panes it holds when more than one; past four
  panes the glyph shows only its frame. Double-click a tab to rename its
  focused session; Enter saves, Escape cancels, and an empty name restores
  the automatic one. Names are saved in `ROOT/tab-names.json`. `+` or
  Ctrl+Shift+T starts a new `$SHELL` in the space's folder in a new tab;
  Ctrl+Tab and Ctrl+Shift+Tab cycle tabs. Panes stay attached while hidden,
  so switching back is instant. Hovering a tab shows `×`, which closes the
  tab but leaves its sessions running in the sidebar; closing the focused
  tab moves to its neighbour. Closing the last tab leaves an empty pane with
  a button that starts your login shell (Ctrl+Shift+T also works); its menu
  is where other session kinds will go. The pointer stays an arrow over the
  terminal.
- **Panes**: Ctrl+Shift+D starts a shell beside the focused pane,
  Ctrl+Shift+S below it; Ctrl+Shift+[ and ] move focus between a tab's
  panes, and clicking a pane focuses it. Each pane, a tab's only one too, has
  a thin header with its
  program's icon, name, and folder (and a state light once it is no longer
  live), then buttons to split right, split down, maximize, and close.
  Maximize fills the tab with that pane until restored; close takes the pane
  out and the session runs on in the sidebar. A shell that exits closes its pane; other programs' ended
  sessions keep theirs until closed. Ctrl+Shift+L switches a tab between two
  layouts of the same panes: **tiled**, splitting the area in rows and
  columns, and **scrolling**, full-height columns at half the width in
  reading order on a strip that scrolls sideways and follows focus. Drag a
  pane by its header onto another to move it into that place; the panes in
  between shift along and the layout keeps its shape. Layouts last until the
  window closes.
- **The terminal card** holds the tabs on top. Saved screens have no cursor.
- **The status bar** shows the current directory (shortened to 32 characters;
  hover for the full path, click to copy it), git branch, changed-file count,
  any error, and zoom.
- **Files** (Ctrl+Shift+E) lists the focused session's current directory with
  git badges (`M`, `A`, `D`, `U`); ignored entries are dimmed and folders expand
  in place. It follows `cd` within about a quarter second and switches with the
  focused pane.
  Ctrl+Shift+B hides the sidebar.
- **Images** (PNG, JPEG, GIF, WebP, BMP, ICO, TIFF, QOI, TGA, DDS) open in a
  viewer tab instead of the text editor. The wheel zooms around the pointer,
  dragging pans, and double-click toggles real size and fit; `+`, `-`, `0`/`F`
  (fit), `1` (real size), arrows, `B` (background) and Ctrl+C work from the
  keyboard. The status bar shows size, format, colour depth and file size,
  and the coordinates and colour under the pointer. Photos turn by their EXIF
  orientation, and the tab reloads when the file changes. The `…` menu opens the
  containing folder or the default app, copies the image or its path, and
  reloads. Only the first frame of an animated GIF shows; SVG opens as text.
- **Zoom** scales the whole interface except terminal text: Ctrl+= / Ctrl+-
  when focus is outside the terminal (click the sidebar or a panel first;
  inside the terminal those keys go to the program). Zoom is remembered per
  monitor; Ctrl+0 returns that monitor to its default. Ctrl+Shift+= /
  Ctrl+Shift+- change only the terminal text size, a point at a time, and
  Ctrl+Shift+0 puts it back.
- **Default size** follows the monitor's physical density on Wayland and X11,
  so text keeps the same apparent size: 100% at about 110 logical pixels per
  inch on a desktop monitor (135 on a laptop panel, 30.5 on a TV), between 80%
  and 160%. The terminal font starts at 17px times that factor. When a monitor
  reports no believable physical size, Wayland falls back to logical height
  (100% at 1440 pixels tall) and X11 to 100%.
- **Settings** live in `$XDG_CONFIG_HOME/limora/settings.json` (default
  `~/.config/limora/settings.json`): `display_zoom` (per-monitor zoom),
  `ui_zoom` (0.5–2.5, used where no monitor zoom is saved), and
  `terminal_font_size` (8–40). Unset values follow the monitor. Terminal rows
  are 1.3× the font size; box-drawing, block, and Powerline characters are
  drawn to fill the whole cell, so TUI borders join without gaps.

The terminal renders the engine's cells with colors, text styles, wide and
combined Unicode, and the cursor; the grid follows the pane size. Keyboard input
and paste go through the engine's encoders. Wheel and Shift+PageUp/PageDown scroll
local scrollback. Mouse reports go to programs that enable mouse tracking; hold
Shift to select text instead. Ctrl+Shift+C/V copy and paste. IME composition is
shown at the cursor and sent on commit. Geist, JetBrains Mono, and Symbols
Nerd Font are built into the app (`assets/fonts/`), so nothing needs
installing; Nerd Font icons in the terminal are drawn from Symbols Nerd Font
and fitted to their cells.

Ctrl+Shift+W (rebindable in Settings) ends the focused pane's session and
closes the pane, asking first when an agent or a program is running. Right-click
a session in the sidebar to Detach it, which closes its pane and leaves the
shell running, or to end it. Closing the window (its close button) detaches
everything: the shell keeps running and the next `limora PATH` reattaches to it. While the
coordinator is unreachable the window keeps the last state, disables input, and
reconnects on its own; input is never queued or retried. Closing waits at most
half a second for the coordinator before giving up. Ended or offline
sessions stay readable. Like the CLI, the window takes the session's single
controller, so a second window on the same session is refused. Recorded clipboard
and other terminal effects never reach the host clipboard, live or on replay.

The window has been tested under X11 (XWayland) by unsetting `WAYLAND_DISPLAY`;
native Wayland startup is untested. A running coordinator keeps launching
workers from the build it started with, even after a rebuild replaces the binary
(on Linux); restart `limora core` to pick up a new build.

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

### Agent status

Programs report what they are doing through the
[Program Status Protocol](https://www.superlogical.com/rex/docs/build/program-status)
(OSC 7501): idle, working, blocked (with `permission`, `question` or `auth`),
done or error, with an optional message and progress. The worker answers the
protocol's feature query, so Claude Code (2.1.295 and later), Codex and
OpenCode 2 report on their own; OpenCode 1.x does not and has no status. An
idle report that replaces working or blocked counts as a finished turn, since
some programs, OpenCode 2 among them, report idle rather than done. Reports are
saved with the session and appear as `process.status` in `status`, keyed by
record id (`""` is the

Working, blocked and idle records end with their program: on exit, at the next
shell prompt (`OSC 133;A`), or within half a second of the reporting process
group disappearing. Each record keeps its own reporter, so one program ending
leaves another's status; a report read after its program exited, with the
shell back in front, goes to that program. Done and error stay until replaced or cleared. A program
that reports nothing has no status, which is not the same as idle.
`tests/fixtures/fake-agent.sh` runs one scripted turn for trying this by hand.
Status changes alone are saved at most ten times a second.

The window shows each session's most urgent record beside it in the sidebar
and on its tab: amber while it needs you, green while it works, and the
accent (red for an error) for a result you have not seen. A result counts as
seen once its session is focused with the window in front; that is kept in
`state.json`. The Agents row counts reporting sessions, shows how many are
waiting on you (or, with none, how many results are new), and opens the one
that most needs you.

The title a program sets (Claude Code's and Codex's conversation titles) is
saved with its session as `process.title`, so the sidebar and tabs keep it for
sessions not open in the window and across restarts. A name you give a tab
still wins.

### Plan usage

The right end of the status bar shows the plan usage of the accounts Claude
Code and Codex are signed in with: for each, the 5-hour and weekly windows as
stacked bars, their shares, and when the tightest resets. A model's own limit
(such as Fable) joins them past 70%. Clicking it opens every limit with its
reset time. Usage is read every five minutes, on refresh, and when the popover
opens on data over a minute old. It uses the token in
`~/.claude/.credentials.json` (or `$CLAUDE_CONFIG_DIR`) and `~/.codex/auth.json`
(or `$CODEX_HOME`), sent only to `api.anthropic.com` and `chatgpt.com` through
`curl` with the headers on its stdin; tokens are never saved or logged. A
provider that is not signed in is left out. Claude Code on macOS keeps its
token in the keychain, which this does not read.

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

These cover the desktop app. To check the build without it:

```sh
cargo clippy --workspace --all-targets --no-default-features -- -D warnings
```

With `cgs`, the equivalent shortcuts are `cgs fmt-check`, `cgs lint`, and
`cgs test`; `cgs lint-headless` checks the build without the desktop app.
Use `cgs test-core`, `cgs test-recovery`, `cgs test-worker`, or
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

- The desktop shows one pane at a time: splits, saved layouts, agent status, the
  file editor, search, and settings are pending; see `docs/plans/`. Ended sessions
  are not reachable from the tabs. Fonts are fixed and the cursor does not blink.
  Graphics protocols, the Kitty
  keyboard protocol, and alternate-scroll mode are not supported. A selection
  follows its rows as output scrolls and is dropped once either end leaves the
  screen; copy takes only what is visible. A failed resize is retried only after the
  window size or connection changes.
- Native mouse reporting, drag-to-copy, and real IME composition have unit or
  headless coverage but no automated native-window test.
- The CLI view supports basic keyboard input, colors, Unicode, resizing, and
  bracketed paste; selection, scrollback navigation, and mouse reporting are
  native-window only.
- The coordinator caps concurrent connections at 16 and recordings per root at 256. Requests are limited to 32 KiB, response/update frames to 512 KiB, and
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

The implementation plans live in `docs/plans/`. Next are workspaces and saved
layouts.
