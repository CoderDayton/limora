# Features

Everything Limora does, one line each, with the number or limit that goes with it. Each links to where the behavior is described in full.

- [Sessions](#sessions)
- [Coming back](#coming-back)
- [Agents](#agents)
- [The window](#the-window)
- [The CLI and the core](#the-cli-and-the-core)

## Sessions

- **Terminals outlive the window.** Each session is a detached PTY worker that records with no viewer attached. Closing the window, killing the coordinator or losing a client leaves the shell running. [Design](design.md#workers-own-the-shells)
- **One unit per session.** On Linux, a release worker runs in its own systemd user scope, so systemd-oomd under memory pressure ends only the session using the memory; the other sessions and the core keep running. [Design](design.md#workers-own-the-shells)
- **Memory and CPU limits.** None until you set one: a default for new sessions, and one per session that can change while it runs. At the memory limit the program is stopped and the pane says so; the shell and its history stay. [CLI](cli.md#session-limits)
- **Deleting a folder ends its session.** Within a second its worker ends the program and exits; moving the folder or trashing it keeps the session running. [CLI](cli.md#session-behavior)
- **Reattach where you left off.** An attachment restores a binary snapshot, then the committed journal after its last applied event. [Design](design.md#snapshots-pin-the-engine)
- **Scrollback back to the first line.** A session keeps its newest 50,000 rows in memory; scrolling up past them loads older ones from the recording. [Design](design.md#older-rows-come-from-the-recording)
- **One controller per session.** One interactive attachment owns input and geometry; a reconnect replaces its token and stale tokens are refused. A second window on the same session is refused. [Design](design.md#one-controller-per-session)
- **Input is never retried.** A paste of up to 1 MiB is queued in the worker until the program has read nothing of it for 2 seconds (at most 30 seconds in all), each byte is written once, and delivery is reported as written, partial or uncertain. [Design](design.md#input-is-never-retried)
- **Durable recordings.** One SQLite database per session, WAL mode with FULL synchronization; an event is acknowledged only after its transaction commits. What was shown survives a power cut on a drive that honours `fsync`; this is argued, not tested. [Design](design.md#when-the-power-fails)
- **Lossless compaction.** Archive blocks hold at most 16 events, gzip-compressed and checksummed; original bytes survive. Nothing compacts automatically. [CLI](cli.md)

## Coming back

- **After a reboot.** Each pane of the saved layout returns to its tab and split with its history and a `restored after restart` line, in a shell in the folder it was last in. Panes are revived side by side, not one after another. [Desktop](desktop.md#coming-back-after-a-restart)
- **Agents resume their own conversation.** The agent that was in front is restarted with its exact conversation id, never the folder's latest. 13 agents are known; Claude Code, Codex, OpenCode and omp are checked against the real CLI. [Desktop](desktop.md#coming-back-after-a-restart)
- **Commands you list run again.** `lc restore add "npm run dev"`, or **Settings → Core**, has the core start that command again after a reboot or a worker crash, with or without a window. [CLI](cli.md#commands-to-run-again)
- **Not everything.** Programs that are not listed get a shell and a note naming them, one-shot agent runs (`claude -p`) are not kept, and an agent with no reported id gets a shell and a note.
- **Removable.** The session hooks and plugins Limora adds to each agent's settings come out again when the setting is turned off, leaving each file as it was.

## Agents

- **Start one.** The tab strip's `+`, the empty pane and New worktree list the installed coding agents (16 known, found on your login shell's PATH); an agent starts typed into a new shell, with your extra arguments per agent. [Desktop](desktop.md#tabs)
- **Status.** Claude Code (2.1.295 and later), Codex and OpenCode 2 report idle, working, blocked, done or error over the Program Status Protocol, shown per session and per tab. [Desktop](desktop.md#agent-status)
- **Alerts.** A chime when an agent finishes and another when it needs you, with a volume setting; an agent's report and its own notification for the same moment alert once. Clicking a desktop notification raises the window and opens its session. [Desktop](desktop.md#agent-status)
- **Auto-approve.** Off by default: Limora can press Enter on an agent's permission requests, for every session or one tab's. Questions and sign-ins are left for you. [Desktop](desktop.md#agent-status)
- **Plan usage.** The status bar shows the 5-hour and weekly usage of the Claude Code and Codex accounts you are signed in with, refreshed every five minutes. [Desktop](desktop.md#plan-usage)
- **Program icons.** A session shows the icon of the program in front, so `claude` inside a shell counts as `claude`. [Desktop](desktop.md#spaces)

## The window

- **Spaces.** Folders saved as spaces, each with its branch, the lines changed since the last commit and its sessions. Add one by browsing to a folder, cloning a repository, or creating a new project: a named folder with an empty git repository. A clone opens as soon as its files are there, and its history follows in the background. [Desktop](desktop.md#spaces)
- **Sidebar layouts.** Cards, an outline tree, or a rail of space tiles with one space shown; all three draw the same worktree groups and tabs. [Desktop](desktop.md#spaces)
- **Worktrees.** Ones made by an agent or in a terminal show under their space within a second. New worktree… makes one on a new or existing branch and opens a shell or an agent in it; Remove worktree… refuses uncommitted changes unless you choose to discard them, and keeps the branch unless asked. [Desktop](desktop.md#spaces)
- **Tabs and panes.** Splits to the right and below, drag to rearrange, drag a tab onto a pane to merge it, resize, maximize, and two layouts of the same panes: tiled, or full-height columns on a strip that scrolls sideways. Hidden panes stay attached, so switching back is instant. [Desktop](desktop.md#panes)
- **Files.** The focused session's folder with git badges and file-type icons; right-click to create, rename, duplicate or trash, and drag rows to move them between folders. Search by file name or contents, with match case, whole word, regex and file filters. [Desktop](desktop.md#files-and-the-status-bar)
- **Changes and History.** Stage, unstage, discard, commit and amend; browse the branch's commits 50 at a time and branch, tag, check out, revert, undo or reset from one. Fetch, pull, push and stash are in the same panel. [Desktop](desktop.md#files-and-the-status-bar)
- **Pull requests.** The PRs tab lists the GitHub repository's pull requests (up to 100) and creates one from your branch. Each opens in a tab with its conversation, diff, commits and checks, where you can comment, review and merge. Needs a GitHub login; the `gh` command is optional. [Desktop](desktop.md#files-and-the-status-bar)
- **Git in the status bar.** Branch, commits to push and pull, and changed lines, with menus to switch branch and to stage, stash, push or discard. [Desktop](desktop.md#files-and-the-status-bar)
- **Editor.** Find and replace with match case, whole word and regex, several carets, a minimap, auto save and format on save; or have files open in your own editor. [Desktop](desktop.md#files-and-the-status-bar)
- **Code navigation.** With a language server, Ctrl+click or F12 goes to a definition, Ctrl+click on a definition or Shift+F12 lists its uses, and hover cards show types, docs and problems and stay open while the pointer is on them. Right-click for navigation, formatting and the clipboard. [Desktop](desktop.md#files-and-the-status-bar)
- **Servers without setup.** Opening a Rust, TypeScript, JavaScript or Python file with no server installed downloads one (rust-analyzer, TypeScript 7, Pyrefly), and Oxfmt and Ruff for formatting; each is a pinned version checked against its SHA-256. Installed servers come first. [Desktop](desktop.md#files-and-the-status-bar)
- **Find in the terminal.** Ctrl+Shift+F searches a pane's whole session, with match case, whole word and regex, highlights every match and jumps to each one (up to 10,000). [Desktop](desktop.md#the-terminal)
- **Terminal links.** Ctrl+click a web address, an OSC 8 hyperlink or a file path in the output; a file opens in a tab at its `:line:column`, also when a program broke the path across rows. [Desktop](desktop.md#the-terminal)
- **Inline images.** Kitty graphics and Sixel in the terminal, including Kitty images placed with Unicode placeholders. [Desktop](desktop.md#the-terminal)
- **Image viewer.** PNG, JPEG, GIF, WebP, BMP, ICO, TIFF, QOI, TGA, DDS and SVG open in a tab with wheel zoom (2% to 3200%), drag panning, pixel readout and EXIF orientation. [Desktop](desktop.md#images)
- **Display-aware size.** Default zoom follows the monitor's density: 100% at about 110 logical pixels per inch, clamped to 80%-160%. Zooming is remembered per monitor. [Desktop](desktop.md#zoom-and-default-size)
- **Themes.** 52 built in, colouring the interface, the editor and the terminals, or the terminals only. Your own are files that repaint the window on save; imports from VS Code, Ghostty, kitty, Alacritty, Windows Terminal, Warp and base16. [Themes](themes.md)
- **Light and dark.** Dark, light, or following the desktop, with a theme for each. Programs that ask are told the terminal's colours. [Desktop](desktop.md#light-and-dark-mode)
- **Keyboard shortcuts.** 18 for tabs, panes, panels and zoom, each of which can be rebound. [Desktop](desktop.md#keyboard-shortcuts)
- **Settings.** Fonts, density, corners, cursor, scrolling, pane sizes, shortcuts and more, applied at once and saved as JSON. [Desktop](desktop.md#settings)
- **Fonts built in.** Geist, JetBrains Mono and Symbols Nerd Font ship in the app; nothing needs installing. [Desktop](desktop.md#the-terminal)
- **Platforms.** Linux, on native Wayland (tested on KDE Plasma) and X11 (XWayland), and Apple Silicon Macs, where only the automated tests have run. On a Mac the shortcuts use Cmd. [Desktop](desktop.md#platform-notes)

## The CLI and the core

- **Same sessions from a terminal.** `lc` lists, starts, attaches to, reads and types into the sessions the window shows; any unique start of an id names one. [CLI](cli.md)
- **A restartable coordinator.** `lc stop` and `lc restart` leave sessions running; a restart costs a reconnect. A core whose `core.sock` is removed stops within about 2 s, so a new one can start. [Design](design.md#a-restartable-coordinator)
- **No GUI dependencies.** The core ships on its own as the `limora-core` crate and the `lc` binary.
- **Bounded by default.** 256 concurrent requests, 2048 attached panes and 4096 recordings per root, all configurable in **Settings → Core** or `ROOT/core.json`. These are bounds, not isolation guarantees. [CLI](cli.md#limits)
- **Measured.** Output throughput, latency, memory and window frame cost are in [Performance](performance.md).
