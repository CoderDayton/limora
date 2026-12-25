# Contributing

Results and bug reports from Macs, and runs of the desktop window on Wayland compositors other than KDE Plasma, are the most useful help right now.

## Checks

```sh
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

On a Mac, run the tests as `TMPDIR=/tmp cargo test --workspace`: its own temporary folder makes the tests' socket paths too long.

These cover the whole workspace, the desktop app included. To check the core without it:

```sh
cargo clippy -p limora-core --all-targets -- -D warnings
```

With `cgs`, the shortcuts are `cgs fmt-check` and `cgs lint`; `cgs lint-headless` checks the core without the desktop app. `cgs test` runs only the `limora` package's tests. `cgs test-core`, `cgs test-recovery`, `cgs test-worker` and `cgs test-coordinator` run focused suites.

The throughput and latency benchmark is an ignored test (3 s of test time in release on the author's machine, 33 sessions, a 32 MiB burst):

```sh
cargo test --release -p limora-core --test bench -- --ignored --nocapture
```

The memory experiments behind [Performance](docs/performance.md#worker-memory-after-a-burst) are ignored tests too:

```sh
cargo test --release -p limora-core --test memory -- --ignored --nocapture --test-threads=1
```

Run `cgs licenses` after changing dependencies or bundled assets; it rewrites `assets/licenses.txt`, the notices behind the Licenses button.

Run `cgs hooks-install` after cloning to install the Lefthook checks (fmt and clippy before commit, the test suite before push).

## What the tests cover

- **Recovery** covers every byte boundary in a fixture containing Unicode, escape sequences, titles, hyperlinks, saved cursors, modes and alternate screens. Other tests cover scrollback and resizing, damaged storage, stale writers, rejected writes, SQLite full errors, and forced termination around transaction boundaries.
- **Compaction** tests reconstruct state entirely from archives, complete partial Unicode and escape sequences, and kill the process during compaction and schema upgrade. The two ignored crash-fixture tests are launched explicitly by their parent tests; they are not missing recovery checks.
- **Worker** integration tests cover launcher independence, working directories, input receipt deduplication and ambiguous delivery, live and output-driven resizing, query replies, termination, storage pauses, malformed and slow clients, failed spawn, recovery after killing the worker, and ending a session whose folder is deleted. Regressions cover termination after the original leader exits, retrying each final persistence stage, same-batch geometry queries, and clipboard denial responses.
- **Coordinator** tests cover duplicate and concurrent starts, coordinator replacement, partial parser restoration, archived update replay, slow viewers, controller handover and immediate detach, directory-selected reconnection with duplicate UUIDs, stopped workers and status deadlines, damaged recordings, private roots, preservation of files at the socket path, and a core stopping once its socket is removed. Replica tests reject sequence gaps, identity changes, corrupt or incomplete snapshots, and invalid stream boundaries.
- **Git** tests (`crates/limora-git`) run against real temporary repositories: status, staging, discarding, commits, stashes, history, branches, worktrees, pull request diffs and checkouts, clones, and the file watcher.
- **Theme** tests load every built-in theme, check that its text reads on every surface, and read each format Import takes.

## Adding a built-in theme

1. Put it in `assets/themes/<family>.json`, in the format of [Themes](docs/themes.md#the-file), with its `author`.
2. For a new file, add its name to `BUNDLED` in `src/desktop/ui/theme/library.rs`; the picker shows them in that order.
3. If its colours come from a source `assets/themes/SOURCES.md` does not name, add the source and its license there, then run `cgs licenses`.
4. Add it to the table and the count in `docs/themes.md`, and to the counts in `README.md`, `docs/features.md` and `docs/desktop.md`.
5. Run `cargo test -p limora theme`.

## Building

The first build needs network access: the Ghostty binding downloads its pinned, checksum-verified source and build dependencies. See [Build](README.md#build) for the toolchain.

## Releasing

1. Set `version` in `Cargo.toml` and the two crates, update `Cargo.lock` with it (the builds use `--locked`), and merge it to `main`.
2. Push the tag, `v` and that version, on a commit of `main`. `release.yml` runs the checks and builds every package. It installs the deb, rpm and pacman packages, the core tarball and `install.sh` in containers of their distributions and starts a session in each, and does the same on a Mac with the core tarball, `install.sh` and the `.dmg`; the AppImage and the Flatpak are built but not run. Then it drafts a release.
3. Publish the draft. `pages.yml` adds it to the signed Flatpak repo and the site on GitHub Pages; pre-releases (`v1.2.0-rc.1`) stay out of it.

Running `release.yml` by hand builds and tests everything without drafting. The scripts are in `packaging/`. When `ghostty-vt` changes, update the Ghostty release files in `packaging/nix/package.nix` too.

`pages.yml` needs Pages set to deploy from GitHub Actions, the secret `FLATPAK_GPG_PRIVATE_KEY` in the `release` environment, and `v*` tags allowed in the `github-pages` environment.
