# Performance

Measured throughput, latency and memory of the worker and coordinator pipeline, and what limits them.

**Splitting the worker into a PTY reader thread, a control thread and the owner thread, and merging output read within 10 ms into one event, raised sustained output from 0.4 to 35.5 MiB/s in one 32 MiB run (86.15 s to 0.92 s) and cut the journal from 8,326 events to 522. Control latency through the coordinator stayed at about 10 ms and attach latency did not change beyond run-to-run variation. Worker memory after the burst is unchanged at about 507 MiB, and the coordinator's after-burst memory is 2.3 times higher (88,356 KiB against 37,732 KiB). Each side is a single run.**

**Encoding each event once, capping glibc arenas at 4 and trimming the heap after a recording's last viewer leaves cut the coordinator's memory 5 s after a 32 MiB burst with every viewer gone from 48,228 KiB to 17,364 and 17,692 KiB (two runs), and its after-burst peak from 76,880 KiB to 59,812 and 60,100 KiB. Worker memory, burst throughput, control latency and attach latency did not move beyond run-to-run variation.**

**Compressing cold scrollback pages in the worker (ghostty's `Terminal::compress`, every 4 MiB of applied output and after 2 s without output) took worker RSS after the 32 MiB burst from 519,032-519,180 KiB to 25,356-25,460 KiB (three runs each, same tree, passes disabled for the baseline). The terminal state is unchanged by it. The bench line is a single repeated 62-character line, which compresses far better than typical output; see [Worker memory](#worker-memory-after-a-burst).**

## How the numbers were taken

```sh
timeout 900 cargo test --release -p limora-core --test bench -- --ignored --nocapture
```

The test is `crates/limora-core/tests/bench.rs`. It starts `lc serve` on a private 0700 tempdir and prints one line per metric.

- Machine: Intel Core i9-13900K (32 logical CPUs), 62.5 GiB RAM (63,971 MiB; 45,546 MiB available at the start of the second run), Linux 7.3.3-1-cachyos. The machine was shared, so other load was present.
- Profile: `release`. Terminal size 120x30.
- Burst: one session runs `yes` with a 62-character line piped through `head -c` for 32 MiB after a `go` input. The reading viewer is the session's controller. The rate is output bytes the viewer received divided by the time from sending `go` to seeing the end marker.
- Control latency: a `Status` request through the coordinator every 20 ms during the burst, timed from connect to answer.
- Attach latency: 32 idle sessions, 64 viewers (2 per session) started together; time from connect to `Ready`.
- Memory: `VmRSS` from `/proc/PID/status`. The "after burst" coordinator figure was taken with 16 extra viewers on the burst session that never read, on top of the 64 idle-session viewers.
- Coordinator RSS "5 s after all viewers left" is read after the burst reader, the 16 stalled viewers and the 64 idle-session viewers are all closed. `BENCH_MALLOC_ARENA_MAX=n` in the environment starts the bench's `lc serve` with `MALLOC_ARENA_MAX=n`; the diagnosis below used it.
- Before is the single-threaded worker: one PTY read, one apply and at most one control connection per 10 ms tick. After is the pipeline described in [Design](design.md#limits).

## Results

| Metric | Before | After | After wake and memory budget | After shared frames, arena cap and trim (two runs) |
| --- | --- | --- | --- | --- |
| Burst throughput | 0.4 MiB/s (32.5 MiB in 86.15 s) | 35.5 MiB/s (32.5 MiB in 0.92 s) | 40.5 MiB/s (32.5 MiB in 0.80 s) | 42.4 and 43.2 MiB/s (0.77 s, 0.75 s) |
| Journal events for the burst | 8,326 | 522 | 522 | 522 |
| Control latency under burst, median / max | 10.9 ms / 13.7 ms (2,782 requests) | 10.0 ms / 10.2 ms (36 requests) | 0.3 ms / 1.5 ms (40 requests) | 0.3 ms / 0.9 ms (38 requests); 0.3 ms / 1.8 ms (37) |
| Attach latency, 64 viewers, median / max | 347.2 ms / 352.1 ms | 328.6 ms / 338.8 ms | 294.7 ms / 304.7 ms | 389.5 ms / 395.8 ms; 383.1 ms / 393.3 ms |
| Coordinator RSS, 32 idle sessions | 7,032 KiB | 7,100 KiB | 7,276 KiB | 6,964 and 7,120 KiB |
| Coordinator RSS, plus 64 viewers | 33,840 KiB | 33,724 KiB | 34,192 KiB | 30,852 and 30,984 KiB |
| Coordinator RSS, after burst with 16 stalled viewers | 37,732 KiB | 88,356 KiB | 76,580 KiB | 59,812 and 60,100 KiB |
| Coordinator RSS, 5 s after all viewers left | not measured | not measured | not measured | 17,364 and 17,692 KiB (48,228 KiB before the change) |
| Worker RSS, idle | 8,712 KiB | 8,840 KiB | 8,912 KiB | 8,724 and 8,712 KiB |
| Worker RSS, after burst | 518,104 KiB | 519,028 KiB | 519,068 KiB | 519,052 and 519,080 KiB |

The third column is a single run of the same bench after two changes: the worker owner now waits on a wake token that the reader and control threads send, instead of on the output queue with a 10 ms timeout, and the coordinator caps the payload its viewer queues retain (16 MiB per recording by default). Control latency under burst fell from about 10 ms to 0.3 ms median, which is consistent with the owner no longer sleeping out its tick; the bench still does not time an idle worker directly. The after-burst coordinator RSS fell by 11,776 KiB (13%) but is still 38,000 KiB above the "before" figure, so the 16 MiB cap on the burst recording does not account for all of that growth; what else holds it was not isolated. The attach latency and throughput differences are within what one run on a shared machine can produce.

Between the first two columns, control latency did not change: both runs sit at about 10 ms, the floor the wake token later removed. The after run has only 36 samples because the burst lasts under a second. Attach latency is a coordinator path the change does not touch; the 5% difference is run-to-run variation until repeated runs say otherwise. The coordinator's after-burst RSS is 50,624 KiB higher; the 17 viewers on the burst session receive the same bytes in under a second instead of over 86 s, but the bench does not isolate which structure holds the memory.

## Keystroke echo latency

| Metric (200 single-byte inputs, 25-35 ms apart) | Journal polled every 25 ms | Worker hints each commit |
| --- | --- | --- |
| Input to the viewer receiving the echo, median / p95 / max | 23.09 / 27.43 / 29.44 ms | 0.83 / 1.84 / 2.19 ms |
| Input to its receipt, median / p95 / max | 1.24 / 1.80 / 2.11 ms | 0.63 / 1.27 / 1.54 ms |

One run each of the `echo_latency` bench in `tests/bench.rs`, same machine and build profile as above: a raw-mode `cat` session with one controlling viewer on the coordinator's socket. The time is taken at the viewer's socket, so it excludes the window's own parsing and drawing. The coordinator used to notice a commit only at its next 25 ms journal poll; the worker now sends a datagram after each commit and the tailer reads at once. The same run's burst throughput (47.2 MiB/s), control latency under burst (0.5 ms median, 7.6 ms max) and memory rows did not move beyond earlier run-to-run variation.

## Window frame cost

A terminal frame in the window keeps each row's backgrounds, symbols and shaped text from earlier frames and rebuilds only rows whose cells changed (the core hands over the same `Arc` for an unchanged row), plus rows under the selection or a solid cursor.

| Workload (one 1440x880 window, one pane, about 80-115 frames/s) | Before | After |
| --- | --- | --- |
| Still screen, one line updating: preparing a frame | 0.75 ms | 0.13 ms |
| Still screen, one line updating: window main thread | 213 ms of CPU per second | 182 ms per second |
| Every row rewritten each frame: preparing a frame | 1.19 ms | 0.96 ms |
| Every row rewritten each frame: window main thread | 375 ms per second | 363 ms per second |

Release builds on Xwayland, the same isolated root and shell workloads for both, one 8 s sample each, timed with temporary timers around the terminal's prepare and paint and from `/proc` for the main thread. Drawing a frame's text took a further 0.3-0.4 ms either way. With a still screen, about 2 ms of each frame's main-thread time is in GPUI and the GPU driver (copying cached views' primitives, the hit-test bounds tree, glyph sprites), which Limora's code does not control. Hiding the sidebar and Files panel moved the main thread by under 4%, and a second idle pane is not redrawn.

## Window redraws

The window's chrome (sidebar, tabs, Files panel, status bar) is one view, rebuilt only when something it shows changes. Spinners, title shimmers, breathing pane outlines, row hover glows and icon buttons are small views of their own, so animating one redraws only it. Spinners, shimmers and outlines share one clock, which slows to a probe when none is on screen. The Files tree and History are virtual lists: only rows in view are built.

| Workload (about 6-8 s each) | Chrome rebuilds before | After |
| --- | --- | --- |
| Pointer sweeping a space header and its session rows, 10 s | 408 | 231 |
| Pointer moving over the sidebar's bottom buttons | 181 | 24 |
| Pointer moving over the tab strip | 144 | 21 |
| Agent working (two spinners), 8 s | 2 | 2 (spinners: 470 small redraws) |
| Shell streaming output, 8 s | 4 | 4 |

Release builds on Xvfb in an isolated root. Hover that changes layout, such as a space header sliding its ⋯ button in, still rebuilds the chrome: a child view whose size changes keeps its old layout in gpui-fast, so it cannot be split out. Set `LIMORA_BENCH=<file>` to have the window append one JSON line every 2 s with each view's redraw count and milliseconds, after `t`, the seconds since it began, for example `{"t":2.0,"shell":[3,0.96],"terminal":[18,0.32],...}`.

## Long sessions

A session holds 50,000 rows in memory and reads older ones back from its recording ([Design](design.md#older-rows-come-from-the-recording)). Before that it held every row. Both sides are release builds on ghostty-vt 0.9.0, one run each: 130x40, random base64 in 63-character lines, then `lc attach --json`.

| Output | Worker RSS | Worker peak | Core peak on attach | Client peak | First answer | On disk |
| --- | --- | --- | --- | --- | --- | --- |
| 16 MiB, every row held | 62 MiB | 112 MiB | 291 MiB | 301 MiB | 0.5 s | 17 MiB |
| 16 MiB | 22 MiB | 168 MiB | 64 MiB | 63 MiB | 0.1 s | 26 MiB |
| 64 MiB, every row held | 212 MiB | 260 MiB | 1,132 MiB | 1,188 MiB | 1.8 s | 67 MiB |
| 64 MiB | 23 MiB | 168 MiB | 68 MiB | 63 MiB | 0.1 s | 81 MiB |
| 128 MiB, every row held | 411 MiB | 457 MiB | 2,251 MiB | 2,370 MiB | 3.9 s | 133 MiB |
| 128 MiB | 23 MiB | 178 MiB | 68 MiB | 63 MiB | 0.1 s | 146 MiB |

The worker's peak is the save every 16 MiB of output: the state is restored and compared before it is kept. The save also holds up the worker. In the bench's 32 MiB burst the longest wait for a control answer went from 9.1 and 8.7 ms to 62.5 and 74.2 ms (two runs each); the median stayed at 0.4 ms, and throughput was 43.6 and 45.0 MiB/s against 43.9 and 46.2 MiB/s.

## Worker memory after a burst

The worker applies output with `Engine::apply` into a ghostty-vt terminal. The figures in this section were taken while it held every row; it now holds [50,000](#long-sessions). The memory figures here and under [Window replica memory](#window-replica-memory) were taken on 0.8.0; the pin is now 0.9.0 and they have not been measured again. In-process attribution (`crates/limora-core/tests/memory.rs`, release, 30x6 terminal, 32 MiB of 64-byte lines in 64 KiB events, one run each; `cargo test --release -p limora-core --test memory -- --ignored --nocapture --test-threads=1`):

| Point | RSS |
| --- | --- |
| Before the engine (includes the 32 MiB of input events) | 36,636 KiB |
| After applying, events dropped | 420,668 KiB; 387,880 KiB after `malloc_trim(0)` |
| After `Terminal::compress`, then `malloc_trim(0)` | 74,868 KiB, then 56,088 KiB |
| After dropping the engine, then `malloc_trim(0)` | 5,444 KiB, then 5,236 KiB |
| Journal `Session` (SQLite plus engine, no threads) after applying | 425,500 KiB; 392,652 KiB trimmed; 9,508 KiB after drop |

The engine owns essentially all of it: about 374 MiB for 516,096 lines (1.55 million wrapped rows), so about 250 bytes of RSS per scrollback row and about 12 bytes per output byte. SQLite adds nothing measurable in-process. The real worker held 519,000 KiB, about 123 MiB (a quarter) more than the in-process session; the cause was not isolated (cross-thread chunk buffers and glibc arena retention are candidates).

What ghostty-vt offers: `Terminal::compress(Incremental | Full)` compresses eligible scrollback pages and reclaims their mapping, and by its documentation changes only the storage representation, never contents or limits. Compressed history is restored transparently when read: `view()` and `comparison_state()` read all of it and bring the process back to 516,500 KiB (`snapshot()` did not, 55,000 KiB more). The worker only reads history for the final checkpoint at exit, so its passes stay compressed. `Full` over a cold 32 MiB burst took 71.8 ms (284 ms for 32 MiB of random printable lines) and a second pass with nothing new took under 1 ms; passes every 4 MiB took 8.3 ms worst (8 passes, 65 ms total). There is no other page-capacity, pool or shrink call in the binding.

State equality is tested by `compress_keeps_state` (in `tests/memory.rs`, part of the normal test run): through SGR, wrapped lines, a resize, a scroll region, tab stops and the alternate screen, `view()` and `comparison_state()` equal those of an engine that never compresses, and a snapshot-restored engine equals the live one after further output.

Worker bench, three runs each, same tree (baseline has the passes disabled):

| | Baseline | With compression |
| --- | --- | --- |
| Worker RSS after burst | 519,180; 519,032; 519,120 KiB | 25,460; 25,356; 25,412 KiB |
| Burst throughput | 43.7; 43.2; 43.5 MiB/s | 42.7; 42.4; 43.4 MiB/s |
| Control latency under burst, median / max | 0.3 ms / 2.4, 1.3, 2.4 ms | 0.3-0.4 ms / 5.8, 6.0, 7.8 ms |

`malloc_trim(0)` after each pass was tried and not kept: two runs without it read 25,580 and 25,476 KiB. The bench's output is one repeated line, so the ratio is the best case; with random printable lines the in-process engine went from about 379 MiB to about 105 MiB (144,384 KiB total with the 32 MiB of input events still held), a 72% cut, not measured through the worker.

## Window replica memory

The desktop keeps one engine per attached session (`Replica`, applied on that attachment's mirror thread, never on the UI thread), capped by the Scrollback rows setting (10k, 25k, 50k or 5k; default 10k). The replica now runs the worker's policy through `Replica::reclaim`, once per tick: a pass after 4 MiB of applied output or once the engine has been quiet for 2 s. Quiet means no output and no history read back, tracked with ghostty's `compression_activity` token, which output and scrolling into compressed pages change and `compress` does not. A tick spends at most 1 ms in incremental steps and continues on the next tick.

What the mirror reads for the window (`client.rs`, `terminal/surface.rs`): a per-frame viewport capture, a link lookup for each rebuilt cell that has one, the scrollbar query behind wheel scrolling, viewport scrolling, key/paste/mouse encoders (mode flags), and Kitty placements when images are on. Selection and copy work on the captured viewport frame. Terminal find reads the whole scrollback as text when a search starts, then only new rows. `view()` and `comparison_state()` are used by the CLI and tests, not by the window.

In-process, release, 130x40, a replica engine driven as the window drives it (`crates/limora-core/tests/memory.rs`, `replica_reads`, one run each, 32 MiB in 64 KiB events, frames captured every 32 events; RSS includes the 32 MiB of input events still held, 70,028 KiB base for the repeated line and 44,728 KiB for random printable 62-column lines; the numbers are after `malloc_trim(0)`):

| Scrollback, content | After burst | After `compress(Full)` | 200 frames at bottom | Scrolled up 5 screens | 105 screens | To top | `view()` over history | Recompressed |
| --- | --- | --- | --- | --- | --- | --- | --- | --- |
| 10k, repeated | 82,456 KiB | 72,680 KiB (0.9 ms) | 72,588 | 73,052 | 77,288 | 77,676 | 83,248 (3.5 ms) | 72,804 (1.2 ms) |
| 50k, repeated | 123,880 KiB | 73,520 KiB (7.8 ms) | 73,592 | 74,472 | 78,788 | 78,780 | 128,376 (24.1 ms) | 74,472 (6.8 ms) |
| unbounded, repeated | 612,848 KiB | 83,284 KiB (79.9 ms) | 83,172 | 83,584 | 87,884 | 88,360 | 652,872 (253.0 ms) | 88,848 (80.8 ms) |
| 10k, random | 55,584 KiB | 47,504 KiB (5.2 ms) | 47,588 | 47,504 | 51,424 | 51,760 | 56,244 (4.7 ms) | 47,512 (5.3 ms) |
| 50k, random | 96,400 KiB | 55,084 KiB (27.8 ms) | 55,096 | 55,084 | 59,020 | 59,348 | 99,748 (33.1 ms) | 55,112 (27.3 ms) |
| unbounded, random | 590,188 KiB | 142,064 KiB (302.6 ms) | 142,040 | 142,072 | 146,776 | 147,092 | 641,688 (374.7 ms) | 157,636 (295.2 ms) |

Per-frame work (capture, link probe, scrollbar query) did not decompress anything: 200 frames at the bottom moved RSS by at most 112 KiB and the worst frame was 0.33-0.42 ms. Decompression is per page touched: scrolling up 105 screens (4,200 rows) brought back 3,800-5,200 KiB, and going to the top 4,200-5,200 KiB, not the history. Pages read stay decompressed until the next pass. Only a read of all history (`view()` as the stand-in for a find) undoes the saving, and the next pass after it recompresses to within 8-15,572 KiB of the first pass (the unbounded random case kept the most, 15,572 KiB more). Terminal find itself was not measured.

Through `Replica` (`replica_policy`: 130x40, 32 MiB of random printable lines, `reclaim()` and a frame capture every 8 events, events dropped before reading, one run each):

| Scrollback | RSS at burst end, no reclaim | With reclaim, burst end | With reclaim, after 2.1 s idle and 2000 ticks | Burst ticks, worst / total | Idle ticks, worst / total |
| --- | --- | --- | --- | --- | --- |
| 10k | 16,988 KiB | 17,208 KiB | 9,132 KiB | 1.21 ms / 63.5 ms | 1.44 ms / 11.7 ms |
| 50k | 58,272 KiB | 58,424 KiB | 16,816 KiB | 1.19 ms / 65.8 ms | 1.93 ms / 38.9 ms |

The saving arrives after the burst, once the engine is quiet; the pages in the retained history are all recent during a burst. At the default 10k rows the saving is about 8 MiB per session, which is small; it grows with the scrollback setting (about 41 MiB at 50k) and with a replica restored from a long recording before the setting prunes it. Compression runs on the mirror thread, so a tick never holds up the UI. With the 1 ms budget the worst tick measured was 1.2-1.9 ms.

`reclaiming_replica_equals_one_that_never_does` and `history_read_back_is_compressed_again_once_quiet` (in `attach.rs`, part of the normal run) check that a replica that compresses gives the same `view()`, `comparison_state()`, captured frames (cells, wraps, cursor, colours), selected text and scrollbar answers at the bottom and scrolled up as one that never does, through SGR, wrapped lines, a resize, a scroll region, tab stops, the alternate screen and further output after compression, and that history read back is compressed again once quiet.

Not measured: the real GPUI process (its RSS, GPU and text-shaping memory, frame times with the pass running), a replica restored from a long recording, Kitty image memory, a live attached worker, several attached sessions at once, and the bytes held by compressed pages (ghostty's memory-usage figures were not bound in 0.8.0; RSS was used).

## Coordinator memory after a burst

The unexplained growth was diagnosed on the code before the change, one run per row, with the bench's new "5 s after all viewers left" line:

| Coordinator RSS | glibc defaults | `MALLOC_ARENA_MAX=2` |
| --- | --- | --- |
| After burst with 16 stalled viewers | 76,880 KiB | 64,840 KiB |
| 5 s after all viewers left | 48,228 KiB | 57,488 KiB |

No viewer is left at the second reading, yet the process held 41,000 KiB more than with 32 idle sessions and no viewers (7,148 KiB), so most of the after-burst figure was freed memory glibc kept, not live data. A repeat with the per-event encoding shared (below) read 70,772 / 46,016 KiB by default and 57,716 / 43,384 KiB with two arenas; the arena cap lowered the peak by 12,000 to 13,000 KiB in every pair, and its effect on the second reading differed in sign between runs. Calling `malloc_trim(0)` one second after a recording's last viewer left took the second reading to 22,672 and 23,920 KiB by default (two runs) and to 16,404 KiB with two arenas (one run).

What the coordinator does now, on Linux with glibc: it encodes each event's wire frame once in the tailer and every viewer writes that buffer (the bytes on the wire are unchanged; the ring holds the frame only, so `viewer_queue_bytes` counts frames, which are several times the output bytes), it caps glibc at 4 arenas at start, and it trims the heap once after a tailer stops. Sharing the frame alone lowered the after-burst peak by about 6,000 KiB (76,880 to 70,772 KiB, one run each).

The peak is still about 29,000 KiB above the 64-viewer baseline. What holds it was not isolated; a viewer that trails the shared queue still encodes the events it reads from the journal itself, which the 16 stalled viewers do, but that was not measured separately.

## Window memory across git refreshes

Every git status pass reads each file that gix cannot prove unchanged. In a submodule with `* text=auto` whose index was written in the same second as its checkout, that is every file, on every refresh. Freeing one large read raises glibc's dynamic mmap threshold, so the next reads of several MiB land in the heap and thread arenas, which keep them. A window left open for a day on a repository with a Vulkan-Headers submodule held 1.8 GiB, mostly copies of those files.

The window now fixes glibc's mmap threshold at 128 KiB at start, so large buffers are mapped and returned when freed. Release window on Xvfb, a fixture repository with a 62 MiB `text=auto` submodule, 30 refreshes 1.5 s apart, one run each:

| Window RSS | Before | After |
| --- | --- | --- |
| 10 s after start | 399 MiB | 283 MiB |
| After 30 refreshes | 801 MiB (565 MiB anonymous) | 287 MiB (69 MiB anonymous) |

The status pass still reads the submodule's files each time, about 41 MiB per refresh in that repository.

## Limits that remain

- The 0.92 s burst moved 522 events of up to 64 KiB, so the figure measures a short run on a fast path; a longer burst was not measured.
- A viewer that trails the shared queue resumes from the journal, so the coordinator's memory under a fast burst depends on viewer behavior, not only on output volume.
- Worker memory after a 32 MiB burst of a repeated line is about 23 MiB, and up to 4 MiB of recent output stays uncompressed until the next pass. Compressed history is decompressed again when read, so each save needs the uncompressed size of the rows held. A pass stalls the owner for up to 8.3 ms (repeated line) per 4 MiB, which raised the burst's worst control latency from about 2 ms to 6-8 ms. See [Design](design.md#limits).
- Output that follows other output within 10 ms can wait up to 10 ms to be merged into one event; a lone echo is sent at once. Measured echo times are in [Keystroke echo latency](#keystroke-echo-latency).
- One run per side on a shared machine.
