# LPT-2675: App thread CPU profile

## Independent OS counter capture

A separately authorized 60-second xperf recording on the same live App ran at 12:41:15–12:42:16 UTC. Windows process and thread CPU counters were sampled at its endpoints. Over the approximately 60.176-second interval, the process accumulated 62.797 CPU seconds (104.35 points of one core), the main thread 55.438 seconds (92.12 points), and the difference was 7.359 seconds (12.23 points). The difference is an aggregate for all other threads, not a single cause. Thread and process reads were not simultaneous, so the split is approximate.

Of 48 threads at the start and 49 at the end, 48 matched by both TID and creation time. Their combined delta was 61.531 seconds, 1.266 seconds below the process delta; thread churn and non-simultaneous reads can contribute to that gap. The endpoint snapshots took about 66 ms and 16 ms. Agent counts from `hc ls --json` were 13 live and 6 working at 12:41:02 UTC, and 13 live and 4 working at 12:42:19 UTC: these are nearby snapshots, not continuous counts or exact endpoint measurements. This workload is not equivalent to LPT-2630's earlier 17-live/6-working observation.

The approximately 49 background points inferred in LPT-2630 were not reproduced in this interval: the counter difference here is approximately 12 points. The workloads are not matched, so this is not evidence that the earlier cause disappeared. The first samply capture below occurred at a different time; its deltas cannot be subtracted from these OS counters to quantify loss.

### Xperf CPU stacks

The xperf trace used 1 ms sampled CPU profiles and context-switch stacks. Analysis filtered PID 30156 to the OS snapshot interval, 3,154,013–63,329,618 microseconds from trace start (60.175605 seconds). The xperf statistics report zero lost events and zero lost buffers. An independent all-background report covering 539 distinct TIDs yielded 7,909 sampled stacks, equal to 64,145 App stacks minus 56,236 main-thread stacks. The endpoint thread list alone accounts for 6,566 background stacks; 1,343 others belong to threads not present in both endpoint snapshots, including short-lived threads. These are not lost events.

| Inclusive path, background threads | Sampled stacks | Share of background stacks | Nominal core points |
|---|---:|---:|---:|
| `core_events::watch` async block | 3,465 | 43.81% | 5.76 |
| `EventLines::finished_helpers` | 2,920 | 36.92% | 4.85 |
| `mods::run_blocking_at` | 737 | 9.32% | 1.22 |
| `Command::spawn_with_attributes` | 671 | 8.48% | 1.12 |
| `run_remote_with_limit` | 603 | 7.62% | 1.00 |

These are inclusive, overlapping stack counts, not additive causes. In particular, `finished_helpers` is a descendant of `watch` and accounts for 84.27% of its samples. Collection and cloning occur underneath it; this is a lead for a single background fix draft, not a second independent cause. The watch estimate exceeds the five-point draft threshold; the draft calls for a before/after recorder delta without an absolute target.

Core points here are sample count × nominal 1 ms / 60.175605 s × 100, a statistical estimate rather than measured function CPU time. The all-process weighted xperf profile reports 64.231 seconds, compared with 62.797 OS process CPU seconds over approximately the same interval; sampling weights and timing differ from OS counters. The report's 64,145 stack records and weighted sample time cannot establish an exact missing-stack rate. Herdr symbols came from the PDB matching the live executable; system symbols were not loaded. Among the 7,909 background stacks, mutually exclusive leaf modules were `ntkrnlmp.exe` 2,464, `herdr-app.exe` 2,374, `ntdll.dll` 2,270, AMD `atidxx64` 228, unknown module 21, and other modules 552. Unknown system functions are not proof that their stacks are missing. The system-wide ETL and generated reports remain private.

On 2026-12-12, a single `samply 0.13.1` attach recorded the live Windows App `0.1.20-fork.218`, PID 30156, without restarting it. The App's main-thread sample span was 72.560 seconds. This profile identifies a background processing path worth investigating, but it does not explain the 49 CPU points inferred in [LPT-2630](lpt-2630-app-cpu.md). The earlier recording and this profile had different workloads and measurement methods. The profile's CPU deltas can also omit execution time.

## Result

The profile contains 60.333 seconds of recorded App thread CPU delta in the selected span, equal to 83.15 points of one core when divided by the span. The main thread accounts for 53.005 seconds (87.85% of the recorded delta); all other threads account for 7.328 seconds (12.15%). These shares describe the recorded deltas, not an independent OS CPU counter.

The largest identified background application path is `core_events::watch` calling `EventLines::finished_helpers`: 2.350 seconds inclusive, or 3.24 points of one core and 3.90% of all recorded App delta. The wider Windows GPUI worker dispatcher contains 3.250 seconds inclusive (4.48 points, 5.39% of App delta), including that path. These figures overlap and cannot be added. They are approximate stack attributions; neither establishes that the path's actual CPU consumption is below five points. The stack also contains cloning and allocation beneath `finished_helpers`, a specific lead for a future investigation.

The samply recording alone did not establish a background cause above five CPU points. The later xperf recording found the overlapping `core_events::watch` path above that threshold and prompted the draft described above. The main thread has a separate large interpreter path already covered by LPT-2630's script-rendering drafts.

## Threads

Each value is the sum of `threadCPUDelta` over the common span, in seconds. A point is one percent of one CPU core averaged over that span; the last column divides by the App's recorded delta. A thread can contain several unrelated paths.

| Thread | Recorded delta, s | Core points | Share of App delta |
|---|---:|---:|---:|
| Main, TID 24328 | 53.005 | 73.05 | 87.85% |
| VSyncProvider | 0.627 | 0.86 | 1.04% |
| Windows worker, TID 51928 | 0.615 | 0.85 | 1.02% |
| Windows worker, TID 51940 | 0.603 | 0.83 | 1.00% |
| Windows worker, TID 27192 | 0.548 | 0.76 | 0.91% |
| Windows worker, TID 31424 | 0.546 | 0.75 | 0.91% |
| Windows worker, TID 2600 | 0.507 | 0.70 | 0.84% |
| hc-reader | 0.415 | 0.57 | 0.69% |
| Remaining App threads | 3.467 | 4.78 | 5.75% |

The 655 App thread records in the profile are not 655 simultaneous threads: 634 have samples and positive delta, and the peak number of overlapping recorded lifetimes is 65. All 655 TIDs are distinct in the processed profile; their process start times match, and their samples fall inside their recorded thread lifetimes. This check found no duplicate records or visible cross-process TID overlap. It cannot rule out a collection error that merged TID reuse before the profile was produced.

## Functions

Inclusive means that the function occurs anywhere in a sampled stack; self means it is the leaf. An inclusive row contains its descendants and can overlap other rows. Stack attribution is approximate, particularly around waits.

| Path or leaf | Threads | Delta, s | Core points | Share of App delta | Attribution |
|---|---|---:|---:|---:|---|
| `JS_CallInternalResume` | All | 37.986 | 52.35 | 62.96% | Inclusive |
| `gpui_windows::dispatcher::run_work_callback` | Other than main | 3.250 | 4.48 | 5.39% | Inclusive |
| `core_events::watch` closure | Other than main | 2.642 | 3.64 | 4.38% | Inclusive |
| `EventLines::finished_helpers` | Other than main | 2.350 | 3.24 | 3.90% | Inclusive |
| `IndexMap` core clone | Other than main | 1.185 | 1.63 | 1.96% | Inclusive |
| `RtlAllocateHeap` | All | 3.829 | 5.28 | 6.35% | Self |
| `JS_CallInternalResume` | All | 3.441 | 4.74 | 5.70% | Self |
| `memcpy` | All | 3.111 | 4.29 | 5.16% | Self |

The allocator leaf is shared by many call paths and is not itself a distinct fixable background cause. The `JS_CallInternalResume` inclusive row is dominated by the main thread and includes descendant work; it is not the self cost of the interpreter. Function and thread tables use the same denominator, so these rows are not additive.

## Capture and symbols

The capture ran from about 11:59:47 to 12:01:05 UTC. The preflight recorded 3,207,560 KiB of free physical memory and the App's start time as 11:41:25 UTC. The App continued running with its existing executable and home. Installation used an interactive elevated scheduled task: its log reports `samply 0.13.1`, a valid Microsoft ADK signature, ADK exit code 0 and the installed Windows Performance Toolkit `xperf.exe`. The capture also ran in an interactive elevated task. A separate verified isolated console delivered Ctrl+C after the controller could not read the locked stderr; both capture tasks were removed.

The published CI release PDB matches the running executable's CodeView identity: GUID `480cf2cc9f8160429d9ca0d2f57a4a36`, age 1. An earlier rebuild for the previously running App produced a different GUID and was not used. Samply's sidecar names many App functions `fun_<RVA>`; offline symbolization with `llvm-symbolizer`, the matching PDB and a copy of the exact executable resolved those addresses. The report uses those names, without modifying the running executable.

The private profile contains other system processes even though the attach targeted one PID. Analysis filters to PID 30156 and the main thread's common sample span, 5221.3652 through 77781.8226 ms in profile time. It sums the sample field `threadCPUDelta` once per row, divides its microseconds by one million for seconds, and divides by 72.5604574 seconds for core points. It does not multiply by sample weight. For inclusive function values it counts each function at most once per sample stack.

The private profile, sidecar and capture logs are local evidence and are not committed. They can contain other processes' data and must not be published.

## Limits

- Samply 0.13.1's Windows conversion places accumulated CPU delta on the next sample stack. For synthetic off-CPU samples, that can be a waiting stack rather than the stack that consumed the CPU. Short waits can cause accumulated delta to be discarded on switch-in. The recorded sum can therefore underestimate CPU and misattribute it across stacks. The conversion is in [Windows profile_context.rs](https://github.com/mstange/samply/blob/samply-v0.13.1/samply/src/windows/profile_context.rs#L1640-L1658); off-CPU grouping is in [context_switch.rs](https://github.com/mstange/samply/blob/samply-v0.13.1/samply/src/shared/context_switch.rs#L182-L217).
- `weight` counts sample equivalents, including synthetic off-CPU time. Multiplying sample weights by the sampling interval would count waits as CPU and would overstate some threads.
- The samply recording did not include a simultaneous OS process CPU counter or a count of working agents. It cannot reconcile its total with the earlier 103-point median or quantify missing CPU. The later independent counter interval is a different workload; the earlier median and a single-span average are different statistics.
- Windows and driver functions without matching symbols retain synthetic names. Inclusive stack rows describe broad paths, not independent causes. Further identification requires validated stack attribution and a workload matched to the comparison.
