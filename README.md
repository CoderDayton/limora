<div align="center">

<img src="assets/icons/limora.png" alt="Limora" width="120">

# Limora

Native desktop workspace for coding agents: close the window, the terminals keep running.

</div>

Limora is an Agentic Development Environment (ADE). Shells run in detached Unix PTY workers that record everything to SQLite, so you can close the window, restart the coordinator or lose a client and reattach to the same live terminal state. A native GPUI window (`limora`) and an interactive CLI attach to the same sessions. The core ships on its own as the `limora-core` crate and the `lc` binary, with no GUI dependencies.

The core provides a restartable coordinator, durable recordings, binary snapshots and lossless history compaction, tested on Linux only. The desktop window handles spaces, tabs, split panes, a Files panel, an image viewer and agent status, and has only been run under X11 (XWayland). It is early software with prototype resource limits, listed in [When not to use this](#when-not-to-use-this).

```
shell/agent -> PTY worker -> SQLite recording -> coordinator -> window or CLI
```

## Features

- **Survives restarts.** Killing the coordinator or closing a client leaves workers and shells running. Attachments resume after their last fully applied event, from a binary snapshot plus the committed journal. See [design](docs/design.md).
- **One controller per session.** One interactive attachment owns input and geometry; a reconnect replaces its token and stale tokens are refused. A second window on the same session is refused.
- **Input is never retried.** A paste of up to 1 MiB is queued in the worker until the program has read nothing of it for 2 seconds (at most 30 seconds in all), each byte is written once, and delivery is reported as written, partial or uncertain.
- **Lossless compaction.** Archive blocks hold at most 16 events, gzip-compressed and checksummed; original bytes survive. Nothing compacts automatically.
- **Agent status.** Claude Code (2.1.295 and later), Codex and OpenCode 2 report idle, working, blocked, done or error over the Program Status Protocol, shown per session and per tab.
- **Plan usage.** The status bar shows the 5-hour and weekly usage of the Claude Code and Codex accounts you are signed in with, refreshed every five minutes.
- **Image viewer.** PNG, JPEG, GIF, WebP, BMP, ICO, TIFF, QOI, TGA and DDS open in a tab with wheel zoom (2% to 3200%), drag panning, pixel readout and EXIF orientation.
- **Display-aware size.** Default zoom follows the monitor's density: 100% at about 110 logical pixels per inch, clamped to 80%-160%.

The full behavior of the window is in the [desktop guide](docs/desktop.md).

## Build

- Rust 1.96 or newer.
- Zig 0.17.x, available as `zig` or through the `ZIG` environment variable.
- A C compiler for bundled SQLite.
- Network access for the first build: the Ghostty binding downloads its pinned, checksum-verified source and Zig fetches its build dependencies.

```sh
cargo build --locked                  # desktop app (limora) and core (lc)
cargo build --locked -p limora-core   # core and CLI only
cargo run -p limora-core --bin lc -- --help
```

The desktop build needs GPUI's Linux system libraries (see Zed's Linux build documentation). The lockfile pins the Ghostty snapshot implementation; session stores record its source commit and the adapter version, and incompatible codecs are rejected instead of opened with unverified semantics.

The window starts `lc` itself, so keep it next to `limora` or on `PATH`. Install, run from login and the launcher entry are covered in [Run from login](docs/desktop.md#run-from-login).

## Usage

Open a folder in the window. It becomes a space and shows the shell last used there, or a new `$SHELL`:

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
| `lc ls`, `new [DIR] [-- CMD]`, `attach` | List sessions, start one in a folder, take one over (`--json` observes) |
| `lc read`, `send`, `receipt`, `resize`, `end`, `info` | Print a session's text, type into it, check a send, resize it, end it, inspect it |
| `lc spaces` | The window's spaces and their live sessions |
| `lc recording show\|verify\|checkpoint\|compact\|...` | Inspect or repair a recording file |

Operational notes: `--root DIR` picks another data folder, which must be owned by you with mode 0700; output is JSON when piped; by default 256 concurrent requests, 2048 attached panes and 4096 recordings per root (all configurable in `ROOT/core.json`); worker status probes take at most 100 ms each with a shared 500 ms budget per listing. Every command and its behavior is in the [CLI reference](docs/cli.md).

## When not to use this

| Situation | Use instead | Why |
| --- | --- | --- |
| You need the program to survive a reboot or a worker crash | A process supervisor such as systemd | Those failures keep committed history, not the running program |
| You need power-loss guarantees | A system with a journaled workflow of its own | Tests cover process crashes, not power loss |
| You run macOS or Windows | A terminal native to that platform | Linux is the only tested platform |
| You need native Wayland or the Kitty keyboard protocol | Another terminal for now | Native Wayland startup is untested; the Kitty keyboard protocol and alternate-scroll mode are not supported |
| You need hard resource isolation | Containers or cgroups | The limits (256 requests, 4096 recordings, 16 MiB frames, 256 MiB snapshots by default) are tunable bounds, not isolation guarantees |
| You record very long sessions | Plan around memory | Memory grows with scrollback; disk-backed paging is pending |

## Contributing

Results from platforms other than Linux and native Wayland runs of the window are the most useful help.

```sh
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

The first build downloads and builds pinned dependencies, so it needs network access and Zig. See [CONTRIBUTING.md](CONTRIBUTING.md) for the focused suites and what the tests cover.

## Docs

- [CLI](docs/cli.md): every `lc` command, the coordinator, worker controls, recordings and compaction
- [Desktop window](docs/desktop.md): spaces, tabs, panes, images, zoom, settings, agent status and plan usage
- [Design](docs/design.md): how the core keeps state durable, its invariants and limits
- [Performance](docs/performance.md): measured output throughput, latency and memory, and what limits them

## License

[Apache License 2.0](LICENSE).
