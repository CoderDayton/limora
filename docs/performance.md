# Performance

Measured throughput, latency and memory of the worker and coordinator pipeline, and what limits them.

**Splitting the worker into a PTY reader thread, a control thread and the owner thread, and merging output read within 10 ms into one event, raised sustained output from 0.4 to 35.5 MiB/s in one 32 MiB run (86.15 s to 0.92 s) and cut the journal from 8,326 events to 522. Control latency through the coordinator stayed at about 10 ms and attach latency did not change beyond run-to-run variation. Worker memory after the burst is unchanged at about 507 MiB, and the coordinator's after-burst memory is 2.3 times higher (88,356 KiB against 37,732 KiB). Each side is a single run.**

**Encoding each event once, capping glibc arenas at 4 and trimming the heap after a recording's last viewer leaves cut the coordinator's memory 5 s after a 32 MiB burst with every viewer gone from 48,228 KiB to 17,364 and 17,692 KiB (two runs), and its after-burst peak from 76,880 KiB to 59,812 and 60,100 KiB. Worker memory, burst throughput, control latency and attach latency did not move beyond run-to-run variation.**

## How the numbers were taken

```sh
timeout 900 cargo test --release -p limora-core --test bench -- --ignored --nocapture
```

The test is `crates/limora-core/tests/bench.rs`. It starts `lc core` on a private 0700 tempdir and prints one line per metric.

- Machine: Intel Core i9-13900K (32 logical CPUs), 62.5 GiB RAM (63,971 MiB; 45,546 MiB available at the start of the second run), Linux 7.3.3-1-cachyos. The machine was shared, so other load was present.
- Profile: `release`. Terminal size 120x30.
- Burst: one session runs `yes` with a 62-character line piped through `head -c` for 32 MiB after a `go` input. The reading viewer is the session's controller. The rate is output bytes the viewer received divided by the time from sending `go` to seeing the end marker.
- Control latency: a `Status` request through the coordinator every 20 ms during the burst, timed from connect to answer.
- Attach latency: 32 idle sessions, 64 viewers (2 per session) started together; time from connect to `Ready`.
- Memory: `VmRSS` from `/proc/PID/status`. The "after burst" coordinator figure was taken with 16 extra viewers on the burst session that never read, on top of the 64 idle-session viewers.
- Coordinator RSS "5 s after all viewers left" is read after the burst reader, the 16 stalled viewers and the 64 idle-session viewers are all closed. `BENCH_MALLOC_ARENA_MAX=n` in the environment starts the bench's `lc core` with `MALLOC_ARENA_MAX=n`; the diagnosis below used it.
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

Control latency did not change: both runs sit at about 10 ms. The bench does not measure an idle worker, so where that floor comes from is not established, and the after run has only 36 samples because the burst lasts under a second. Attach latency is a coordinator path the change does not touch; the 5% difference is run-to-run variation until repeated runs say otherwise. The coordinator's after-burst RSS is 50,624 KiB higher; the 17 viewers on the burst session receive the same bytes in under a second instead of over 86 s, but the bench does not isolate which structure holds the memory.

## Coordinator memory after a burst

The unexplained growth was diagnosed on the code before the change, one run per row, with the bench's new "5 s after all viewers left" line:

| Coordinator RSS | glibc defaults | `MALLOC_ARENA_MAX=2` |
| --- | --- | --- |
| After burst with 16 stalled viewers | 76,880 KiB | 64,840 KiB |
| 5 s after all viewers left | 48,228 KiB | 57,488 KiB |

No viewer is left at the second reading, yet the process held 41,000 KiB more than with 32 idle sessions and no viewers (7,148 KiB), so most of the after-burst figure was freed memory glibc kept, not live data. A repeat with the per-event encoding shared (below) read 70,772 / 46,016 KiB by default and 57,716 / 43,384 KiB with two arenas; the arena cap lowered the peak by 12,000 to 13,000 KiB in every pair, and its effect on the second reading differed in sign between runs. Calling `malloc_trim(0)` one second after a recording's last viewer left took the second reading to 22,672 and 23,920 KiB by default (two runs) and to 16,404 KiB with two arenas (one run).

What the coordinator does now, on Linux with glibc: it encodes each event's wire frame once in the tailer and every viewer writes that buffer (the bytes on the wire are unchanged; the ring holds the frame only, so `viewer_queue_bytes` counts frames, which are several times the output bytes), it caps glibc at 4 arenas at start, and it trims the heap once after a tailer stops. Sharing the frame alone lowered the after-burst peak by about 6,000 KiB (76,880 to 70,772 KiB, one run each).

The peak is still about 26,000 KiB above the 64-viewer baseline. What holds it was not isolated; a viewer that trails the shared queue still encodes the events it reads from the journal itself, which the 16 stalled viewers do, but that was not measured separately.

## Limits that remain

- The 0.92 s burst moved 522 events of up to 64 KiB, so the figure measures a short run on a fast path; a longer burst was not measured.
- A viewer that trails the shared queue resumes from the journal, so the coordinator's memory under a fast burst depends on viewer behavior, not only on output volume.
- Worker memory after a 32 MiB burst is about 519 MiB because scrollback is held in memory; see [Design](design.md#limits). A per-recording scrollback limit was tried and not shipped: an engine restored from a checkpoint keeps more history than one that replayed the journal (909 against 1,020 rows after 6 MiB of output under a 1 MiB limit), so the engine rebuilt from a checkpoint would not match the live one (full replay did match it). Only the engine-level case was measured.
- Output read within 10 ms is merged into one event, so an interactive echo can reach the recording up to 10 ms after the program wrote it; the earlier worker's tick had the same bound. Latency of single keystrokes was not measured.
- One run per side on a shared machine.
