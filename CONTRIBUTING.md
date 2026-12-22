# Contributing

Results and bug reports from platforms other than Linux, and runs of the desktop window on Wayland compositors other than KDE Plasma, are the most useful help right now.

## Checks

```sh
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

These cover the desktop app. To check the build without it:

```sh
cargo clippy -p limora-core --all-targets -- -D warnings
```

With `cgs`, the shortcuts are `cgs fmt-check`, `cgs lint` and `cgs test`; `cgs lint-headless` checks the build without the desktop app. `cgs test-core`, `cgs test-recovery`, `cgs test-worker` and `cgs test-coordinator` run focused suites.

The throughput and latency benchmark is an ignored test (3 s of test time in release on the author's machine, 33 sessions, a 32 MiB burst):

```sh
cargo test --release -p limora-core --test bench -- --ignored --nocapture
```

Run `cgs licenses` after changing dependencies or bundled assets; it rewrites `assets/licenses.txt`, the notices behind the Licenses button.

Run `cgs hooks-install` after cloning to install the Lefthook checks (fmt and clippy before commit, the test suite before push).

## What the tests cover

- **Recovery** covers every byte boundary in a fixture containing Unicode, escape sequences, titles, hyperlinks, saved cursors, modes and alternate screens. Other tests cover scrollback and resizing, damaged storage, stale writers, rejected writes, SQLite full errors, and forced termination around transaction boundaries.
- **Compaction** tests reconstruct state entirely from archives, complete partial Unicode and escape sequences, and kill the process during compaction and schema upgrade. The two ignored crash-fixture tests are launched explicitly by their parent tests; they are not missing recovery checks.
- **Worker** integration tests cover launcher independence, working directories, input receipt deduplication and ambiguous delivery, live and output-driven resizing, query replies, termination, storage pauses, malformed and slow clients, failed spawn, recovery after killing the worker, and ending a session whose folder is deleted. Regressions cover termination after the original leader exits, retrying each final persistence stage, same-batch geometry queries, and clipboard denial responses.
- **Coordinator** tests cover duplicate and concurrent starts, coordinator replacement, partial parser restoration, archived update replay, slow viewers, controller handover and immediate detach, directory-selected reconnection with duplicate UUIDs, stopped workers and status deadlines, damaged recordings, private roots, preservation of files at the socket path, and a core stopping once its socket is removed. Replica tests reject sequence gaps, identity changes, corrupt or incomplete snapshots, and invalid stream boundaries.
- **Git** tests (`crates/limora-git`) run against real temporary repositories: status, staging, discarding, commits, stashes, history, branches, worktrees, pull request diffs and checkouts, and the file watcher.

## Building

The first build needs network access: the Ghostty binding downloads its pinned, checksum-verified source and Zig fetches its build dependencies. See [Build](README.md#build) for the toolchain.
