<div align="center">

<img src="assets/icons/limora.png" alt="Limora" width="120">

# Limora

Native desktop workspace for coding agents: close the window, the terminals keep running.

</div>

Limora is an Agentic Development Environment (ADE). Shells run in detached Unix PTY workers that record everything to SQLite, so you can close the window, restart the coordinator or lose a client and reattach to the same live terminal state. A native GPUI window (`limora`) and an interactive CLI attach to the same sessions. The core ships on its own as the `limora-core` crate and the `lc` binary, with no GUI dependencies.

The core provides a restartable coordinator, durable recordings, binary snapshots and lossless history compaction, tested on Linux only. The desktop window handles spaces, tabs, split panes, files, git, GitHub pull requests, an image viewer and agent status, and runs on native Wayland (tested on KDE Plasma) and under X11 (XWayland). It is early software with prototype resource limits, listed in [When not to use this](#when-not-to-use-this).

```
shell/agent -> PTY worker -> SQLite recording -> coordinator -> window or CLI
```

## Features

- **Terminals outlive the window.** Closing the window, killing the coordinator or losing a client leaves the shells running. Reattaching picks up after the last applied event, from a binary snapshot plus the committed journal. See [design](docs/design.md).
- **Comes back after a reboot.** Each pane returns to its tab and split with its history, a shell in the folder it was in, and the coding agent that was in front resumed in its own conversation by exact id (`claude --resume ID`, `codex resume ID`). 13 agents are known; 4 are checked against the real CLI. Other commands (`npm run dev`, a server) run again if you list them with `lc restore add`. See [Coming back after a restart](docs/desktop.md#coming-back-after-a-restart).
- **Agent status.** Claude Code (2.1.295 and later), Codex and OpenCode 2 report idle, working, blocked, done or error over the Program Status Protocol, shown per session and per tab.
- **Plan usage.** The status bar shows the 5-hour and weekly usage of the Claude Code and Codex accounts you are signed in with, refreshed every five minutes.
- **Git and pull requests.** Stage, commit, browse history and switch branches beside the terminal, and open, review and merge GitHub pull requests in a tab. See [Files and the status bar](docs/desktop.md#files-and-the-status-bar).
- **Themes.** 52 built in, for the interface, the editor and the terminals, with one each for light and dark mode. Make your own in a file that repaints the window as you save, or import one from VS Code, Ghostty, kitty and others. See [Themes](docs/themes.md).

Everything else, with its limits, is in [Features](docs/features.md); the full behavior of the window is in the [desktop guide](docs/desktop.md).

## Install

For x86-64 Linux with glibc 2.35 or newer. The script installs into `~/.local` without root; `--core` installs only `lc`, which is statically linked and runs on any x86-64 Linux:

```sh
curl -fsSL https://raw.githubusercontent.com/CoderDayton/limora/main/install.sh | sh
curl -fsSL https://raw.githubusercontent.com/CoderDayton/limora/main/install.sh | sh -s -- --core
```

It also takes `--version VERSION`, `--prefix DIR` (an absolute path) and `--uninstall`, which leaves your sessions and settings. It needs `curl`, `tar` and `sha256sum`, and the app needs `libxkbcommon-x11`.

Flatpak, updated with your other Flatpaks:

```sh
flatpak install --user https://coderdayton.github.io/limora/limora.flatpakref
```

Nix:

```sh
nix run github:CoderDayton/limora -- .
nix profile install github:CoderDayton/limora#limora-core   # only lc
```

The [releases page](https://github.com/CoderDayton/limora/releases) has deb, rpm and pacman packages, as `limora` (the app with `lc`) and `limora-core` (only `lc`), plus an AppImage, a Flatpak file, tarballs and `SHA256SUMS`. The packages conflict with mono, which also installs `/usr/bin/lc`. In the AppImage and the Flatpak, `lc` is the first argument: `flatpak run io.github.CoderDayton.limora lc ls`. Without arguments, both open your home folder.

## Build

- Rust 1.100 or newer; 1.96 is enough for the core alone.
- Zig 0.17.x, available as `zig` or through the `ZIG` environment variable.
- A C compiler for bundled SQLite.
- Network access for the first build: the Ghostty binding downloads its pinned, checksum-verified source and build dependencies.

```sh
cargo build --locked                  # desktop app (limora) and core (lc)
cargo build --locked -p limora-core   # core and CLI only
cargo run -p limora-core --bin lc -- --help
```

The desktop build needs GPUI's system libraries. On Debian and Ubuntu:

```sh
sudo apt-get install build-essential cmake curl git pkg-config libfontconfig-dev libwayland-dev libxcb1-dev libxkbcommon-dev libxkbcommon-x11-dev
```

The lockfile pins the Ghostty snapshot implementation; session stores record its source commit and the adapter version, and incompatible codecs are rejected instead of opened with unverified semantics.

At run time the window uses `git`, and `curl` for pull requests, plan usage, update checks and language tool downloads.

The window starts `lc` itself, so keep it next to `limora` or on `PATH`. Run from login and the launcher entry are covered in [Run from login](docs/desktop.md#run-from-login).

## Usage

Open a folder in the window. It becomes a space and shows the session last used there, another one running in it, or a new `$SHELL`:

```sh
limora .
```

Or drive the same sessions from the CLI. `lc` works on the window's data folder, and any unique start of an id names a session:

```sh
lc restart          # start the core, or pick up a new build
lc new ~/src/app    # prints the new session's id
lc ls
lc attach a1b2c3d4
```

Press Ctrl-] to detach; the shell keeps running.

| Command | What it does |
| --- | --- |
| `limora FOLDER` | Save the folder as a space and open the window (the only `limora` command) |
| `lc serve`, `stop`, `restart`, `status` | Run the core in the foreground, stop it (sessions keep running), restart it in the background, check on it |
| `lc ls`, `new [DIR] [-- CMD]`, `attach` | List sessions, start one in a folder, use one in this terminal (`--json` observes) |
| `lc read`, `send`, `receipt`, `resize`, `end`, `info` | Print a session's text, type into it, check a send, resize it, end it, inspect it |
| `lc spaces` | The window's spaces and their live sessions |
| `lc restore ls`, `add`, `rm` | The commands to run again after a reboot or a worker crash |
| `lc recording show\|verify\|checkpoint\|compact\|...` | Inspect or repair a recording file |

Operational notes: `--root DIR` picks another data folder, which must be owned by you with mode 0700; output is JSON when piped; by default 256 concurrent requests, 2048 attached panes and 4096 recordings per root (all configurable in `ROOT/core.json`); worker status probes take at most 100 ms each with a shared 500 ms budget per listing. Every command and its behavior is in the [CLI reference](docs/cli.md).

## When not to use this

| Situation | Use instead | Why |
| --- | --- | --- |
| You need a service kept up at all times | A process supervisor such as systemd | A listed command runs again after a reboot or a worker crash, from its start and once the core runs; one that exits on its own is not restarted |
| You need power-loss safety proven by test | A system tested by cutting its power | What Limora has shown or confirmed is synced to disk first, but that is [argued from the code](docs/design.md#when-the-power-fails), not tested, and needs a drive that honours `fsync` |
| You run macOS or Windows | A terminal native to that platform | Linux is the only tested platform |
| You scroll pagers such as `less` or `man` with the wheel | Another terminal for now | Alternate-scroll mode is not supported, so the wheel does nothing in a full-screen program that does not ask for mouse reports |
| You need hard resource isolation | Containers or cgroup limits | Each session gets its own systemd scope but no memory or CPU limit; the limits (256 requests, 4096 recordings, 16 MiB frames, 256 MiB snapshots by default) are tunable bounds, not isolation guarantees |
| You record very long sessions | Plan around memory | A session's worker holds its whole scrollback in memory, without a limit. Cold pages are compressed (a 32 MiB burst of one repeated line drops from about 507 MiB to 25 MiB), but output that compresses poorly keeps more, and disk-backed paging is pending |

## Contributing

Results from platforms other than Linux, and from Wayland compositors other than KDE Plasma, are the most useful help.

```sh
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

The first build downloads and builds pinned dependencies, so it needs network access and Zig. See [CONTRIBUTING.md](CONTRIBUTING.md) for the focused suites and what the tests cover.

## Docs

- [Features](docs/features.md): everything Limora does, with the number or limit that goes with it
- [CLI](docs/cli.md): every `lc` command, the coordinator, worker controls, recordings and compaction
- [Desktop window](docs/desktop.md): spaces, tabs, panes, files, git and pull requests, images, zoom, keyboard shortcuts, settings, light and dark mode, coming back after a restart, agent status and plan usage
- [Themes](docs/themes.md): the built-in themes, making and importing your own, and the file format
- [Design](docs/design.md): how the core keeps state durable, its invariants and limits
- [Performance](docs/performance.md): measured output throughput, latency, memory and window frame cost, and what limits them

## License

[Apache License 2.0](LICENSE).
