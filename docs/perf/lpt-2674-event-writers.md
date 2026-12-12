# LPT-2674: App request and document event writers

## Result

After admitting a request to an App mailbox, the Pi orchestration client writes `herdr.app.request` once as a wake-up. A followed helper is a recurring source of requests: its follower calls `agent.list` every poll, and calls `agent.inspect` as well when the helper is not working or waking. The follower continues after reporting an idle stop. The delay is two seconds **after** the calls return. This is a plausible contributor to the observed traffic, not a measured breakdown by caller or command.

A successful untracked request with a successful acknowledgement normally writes the mailbox document four times: the client submits, the App claims and completes, and the client acknowledges. It also updates the caller's request label once. Tracked receipts, retries and exceptional paths can change the count. The historical ratio of 18,606 document events to 4,604 observed request-label changes is 4.04, consistent with the protocol but not evidence that every document event came from it. These writes serve dispatch and recovery; the ratio alone does not justify removing them.

`ho.*` is not a unique document class: App mailbox names and helper-ownership documents share that prefix. Ownership changes on actual claim, release and transfer; no recurring ownership no-op writer was established. Other document classes include request receipts, layout and notification delivery. Arbitrary external Core clients were not exhaustively examined.

## Observations

| Recording | Events/s | Doc events/s | Request-label changes/s | Workload |
|---|---:|---:|---:|---|
| [LPT-2630](lpt-2630-app-cpu.md), 05:34–05:44 UTC | 39.81 | 30.96 | 7.66 | 17 live agents, median 6 working; counters on |
| LPT-2674, 10:22–10:32 UTC | 39.75 | 30.06 | 7.37 | median 22 live agents (20–24), median 12 working (5–18); counters off |

Both recordings were made on the live laptop on 2026-12-12. For LPT-2674, `scripts/perf/recorder` and `scripts/perf/event_rates` ran concurrently without restarting the App; the event file has 601 one-second bins, with 23,888 events, 18,068 doc events and 4,430 observed request-label changes. The recorder has 118 samples. Files: `~/.local/state/herdr-perf-lpt2674/20261212T102200Z.jsonl` and `~/.local/state/herdr-perf-lpt2674/events.jsonl` on the laptop. Both `event_rates` outputs retain event totals and counts of label-key changes, not document names, values, operations, request IDs, commands or callers. They do not identify the writers of the counted events. The recordings have different workloads and are not a before/after comparison.

Immediately after the fresh recording, a snapshot of visible Pi pending relationships showed 20 subagent/replica relations across 8 parents: 10 helpers displayed idle and 10 working. This is a point in time, not a time-weighted count during the recording; a pending relation alone does not prove that its follower polled throughout. With negligible latency, 10 idle and 10 working followers would approach 15 requests/s from the code (two requests per idle poll, one per working poll). Actual rate is lower as calls take time. This upper-bound model cannot determine the follower share of 7.37/s, bound other callers' share, or establish the historical 7.66/s attribution.

## Source paths and scope

- `integrations/orchestration/client.mjs`, `requestViaMailbox`: submits a mailbox entry, changes `herdr.app.request`, waits for a response and acknowledges it. `src/app_mailbox.rs` claims and finishes it.
- `pi-agent-ide/integrations/herdr/src/replicate.ts` and `wait.ts`: one continuing follower loop per helper; a poll lists agents and, for stopped targets, inspects them. A multi-agent explicit wait shares its list per poll and finishes after two matching stopped observations.
- `integrations/orchestration/orchestration.mjs`: subagent startup temporarily inspects at one-second intervals after responses, up to its startup deadline. Relocation, recovery and ownership add conditional requests.
- `integrations/orchestration/ownership.mjs`, `src/helper_relations.rs` and `src/ownership_transfer.rs`: ownership document naming and writes. `src/mirror_sync.rs` handles layout documents.

The Pi and App source checked was the local source at the time of this investigation; it is not established to be identical to all versions in the historical recording. A change to idle follower polling needs to preserve stop delivery, wake and ownership/relocation behavior and be tested under a controlled same-workload before/after with a real request round trip. It is not established here whether existing Core events are sufficient to replace polling safely.
