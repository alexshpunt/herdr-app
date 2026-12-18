//! Project the core's event stream into the window, alongside periodic work.

use super::AppWindow;
use crate::hc::{Core, EventLines, Pushed, Stream};
use crate::mirror_sync::{self, Outcome};
use crate::mods;
use async_channel::{Receiver, TryRecvError};
use gpui::{AsyncWindowContext, BackgroundExecutor, Task, WeakEntity};
use serde_json::{Value, json};
use std::future::{Future, poll_fn};
use std::pin::{Pin, pin};
use std::sync::Arc;
use std::task::Poll;
use std::time::Duration;

const MAINTENANCE_INTERVAL: Duration = Duration::from_millis(500);
const MACHINE_INTERVAL: Duration = Duration::from_millis(2500);
const MAX_BATCH_FRAMES: usize = 64;

struct Subscription {
    channel: u32,
    events: Receiver<Stream>,
}

struct Opened {
    snapshot: Option<(Subscription, EventLines)>,
    local_document: Option<(String, Outcome)>,
}

fn open(executor: &BackgroundExecutor, core: Arc<Core>, initial: bool) -> Task<Opened> {
    executor.spawn(async move {
        let snapshot = core.subscribe().ok().map(|(channel, events, snapshot)| {
            (Subscription { channel, events }, EventLines::new(&snapshot))
        });
        // Restore the local layout before publishing its live terminals.
        let local_document = initial.then(|| {
            mirror_sync::round(
                &core,
                mirror_sync::Work {
                    machine: String::new(),
                    version: 0,
                    write: None,
                    backup_legacy: false,
                },
            )
        });
        Opened {
            snapshot,
            local_document,
        }
    })
}

struct MachineListing {
    result: Option<Value>,
    delay: Duration,
}

fn list_machines(
    executor: &BackgroundExecutor,
    core: Arc<Core>,
    delay: Duration,
) -> Task<MachineListing> {
    let timer = executor.timer(delay);
    let clock = executor.clone();
    executor.spawn(async move {
        timer.await;
        let started = clock.now();
        let result = core.call("machine.list", json!({})).ok();
        let delay = MACHINE_INTERVAL.saturating_sub(clock.now() - started);
        MachineListing { result, delay }
    })
}

enum Wake {
    Maintenance,
    Opened(Opened),
    Machines(MachineListing),
    Event(Option<Stream>),
}

async fn wait(
    maintenance: &mut Task<()>,
    mut opening: Option<Pin<&mut Task<Opened>>>,
    machines: Option<&mut Task<MachineListing>>,
    events: Option<&Receiver<Stream>>,
) -> Wake {
    let mut machines = machines.map(Pin::new);
    let mut event = pin!(async {
        match events {
            Some(events) => events.recv().await.ok(),
            None => std::future::pending().await,
        }
    });
    poll_fn(|cx| {
        // Check the deadlines before the receiver so a busy stream cannot starve them.
        if Pin::new(&mut *maintenance).poll(cx).is_ready() {
            return Poll::Ready(Wake::Maintenance);
        }
        if let Some(task) = &mut opening
            && let Poll::Ready(result) = task.as_mut().poll(cx)
        {
            return Poll::Ready(Wake::Opened(result));
        }
        if let Some(task) = &mut machines
            && let Poll::Ready(result) = task.as_mut().poll(cx)
        {
            return Poll::Ready(Wake::Machines(result));
        }
        if let Poll::Ready(first) = event.as_mut().poll(cx) {
            return Poll::Ready(Wake::Event(first));
        }
        Poll::Pending
    })
    .await
}

/// Include the frame that woke us, then consume only the backlog of this turn.
/// The credit goes back for every DATA frame, including a split or ignored line.
fn drain(
    first: Option<Stream>,
    events: &Receiver<Stream>,
    lines: &mut EventLines,
    mut credit: impl FnMut(usize),
) -> (Pushed, bool) {
    let mut pushed = Pushed::default();
    let frames = std::iter::once(first.ok_or(TryRecvError::Closed))
        .chain(std::iter::repeat_with(|| events.try_recv()));
    for next in frames.take(MAX_BATCH_FRAMES) {
        match next {
            Ok(Stream::Data(bytes)) => {
                pushed.merge(lines.push(&bytes));
                credit(bytes.len());
            }
            Ok(Stream::InputRejected(_)) => continue,
            Ok(Stream::SizeControl { .. }) => continue,
            Err(TryRecvError::Empty) => break,
            Ok(Stream::Closed(_) | Stream::Lost) | Err(TryRecvError::Closed) => {
                pushed.docs = true;
                return (pushed, true);
            }
        }
    }
    (pushed, false)
}

fn project(
    lines: &EventLines,
    hello: &Value,
    machines: &Value,
    finished_changed: bool,
) -> (Value, Option<Value>) {
    (
        lines.live_for(hello, machines),
        finished_changed.then(|| lines.finished_helpers()),
    )
}

pub(super) async fn watch(this: WeakEntity<AppWindow>, cx: &mut AsyncWindowContext) {
    let executor = cx.background_executor().clone();
    let mut maintenance = executor.timer(MAINTENANCE_INTERVAL);

    // Every task and the cached projections belong to this particular core.
    while let Ok((core, generation)) =
        this.update(cx, |this, _| (this.core.clone(), this.core_generation))
    {
        let remote_watch = crate::remote_watch::start(core.clone());
        let mut subscription: Option<Subscription> = None;
        let mut opening = Some(Box::pin(open(&executor, core.clone(), true)));
        let mut machines = None;
        let mut known_machines = Arc::new(Value::Null);
        let mut event_lines = EventLines::default();
        let mut has_snapshot = false;

        loop {
            let wake = wait(
                &mut maintenance,
                opening.as_mut().map(|task| task.as_mut()),
                machines.as_mut(),
                subscription.as_ref().map(|s| &s.events),
            )
            .await;
            let tick = matches!(wake, Wake::Maintenance);
            let mut local_document = None;
            let mut machine_list = None;
            let mut watching = None;
            let mut seen = None;
            let mut refresh_documents = false;
            let mut layout_versions = Default::default();
            let mut ownership_docs = Default::default();
            let mut remote_watch_docs = Default::default();
            let mut removed_terminals = Default::default();
            let mut ownership_peers_changed = false;
            let mut parked_docs = false;
            let mut listed = None;
            let mut received_event = false;

            match wake {
                Wake::Maintenance => {
                    maintenance = executor.timer(MAINTENANCE_INTERVAL);
                    if subscription.is_none() && opening.is_none() {
                        opening = Some(Box::pin(open(&executor, core.clone(), false)));
                    }
                }
                Wake::Opened(result) => {
                    opening = None;
                    local_document = result.local_document;
                    if local_document.is_some() {
                        machines = Some(list_machines(&executor, core.clone(), Duration::ZERO));
                    }
                    if let Some((stream, mut lines)) = result.snapshot {
                        watching = Some(true);
                        refresh_documents = local_document.is_none();
                        seen = Some(lines.take_seen());
                        listed = Some(project(&lines, &core.hello, &known_machines, true));
                        if let Some(old) = subscription.take() {
                            core.detach(old.channel);
                        }
                        subscription = Some(stream);
                        event_lines = lines;
                        has_snapshot = true;
                    }
                }
                Wake::Machines(MachineListing { result, delay }) => {
                    // One request at a time; even a timed-out request stays off the event path.
                    machines = Some(list_machines(&executor, core.clone(), delay));
                    if let Some(result) = result {
                        if *known_machines != result {
                            if has_snapshot {
                                listed = Some(project(&event_lines, &core.hello, &result, false));
                            }
                            ownership_peers_changed = true;
                            known_machines = Arc::new(result.clone());
                        }
                        machine_list = Some(result);
                    }
                }
                Wake::Event(first) => {
                    received_event = true;
                    let stream = subscription
                        .take()
                        .expect("only woke on an active subscription");
                    let event_core = core.clone();
                    let known_machines = known_machines.clone();
                    let (stream, lines, closed, pushed, terminal_list) = executor
                        .spawn(async move {
                            let (pushed, closed) =
                                drain(first, &stream.events, &mut event_lines, |n| {
                                    event_core.credit(stream.channel, n)
                                });
                            let listed = pushed.terminals.then(|| {
                                project(
                                    &event_lines,
                                    &event_core.hello,
                                    &known_machines,
                                    pushed.finished_helpers,
                                )
                            });
                            (stream, event_lines, closed, pushed, listed)
                        })
                        .await;
                    if closed {
                        // Retry on maintenance, not in a tight loop on a dead connection.
                        watching = Some(false);
                    } else {
                        subscription = Some(stream);
                    }
                    event_lines = lines;
                    seen = Some(event_lines.take_seen());
                    listed = terminal_list;
                    refresh_documents = pushed.docs;
                    layout_versions = pushed.layout_versions;
                    ownership_docs = pushed.ownership_docs;
                    remote_watch_docs = pushed.remote_watch_docs;
                    removed_terminals = pushed.removed_terminals;
                    parked_docs = pushed.parked_docs;
                    if pushed.woke && opening.is_none() {
                        opening = Some(Box::pin(open(&executor, core.clone(), false)));
                    }
                }
            }

            if listed.is_some()
                || !remote_watch_docs.is_empty()
                || !removed_terminals.is_empty()
                || refresh_documents
                || watching == Some(true)
                || ownership_peers_changed
            {
                remote_watch.update(
                    listed.as_ref().map(|(live, _)| live.clone()),
                    remote_watch_docs,
                    refresh_documents || watching == Some(true),
                    ownership_peers_changed.then(|| known_machines.as_ref().clone()),
                    removed_terminals,
                );
            } else if received_event {
                remote_watch.retry();
            }

            match this.update_in(cx, |this, window, cx| {
                if generation != this.core_generation {
                    return false;
                }
                if let Some((seen, resynced)) = seen {
                    // The core applied our writes, or a fresh snapshot made the labels authoritative again.
                    if resynced {
                        this.written_seen.clear();
                    } else if !seen.is_empty() {
                        this.written_seen
                            .retain(|a, w| seen.get(a).is_none_or(|s| s < w));
                    }
                }
                if let Some(watching) = watching {
                    this.documents_watching = watching;
                    mods::set_relation_core(watching.then_some(&core));
                }
                if watching != Some(false)
                    && (tick
                        || watching == Some(true)
                        || refresh_documents
                        || ownership_peers_changed
                        || !ownership_docs.is_empty())
                {
                    let scan =
                        watching == Some(true) || refresh_documents || ownership_peers_changed;
                    let peers = if scan {
                        known_machines["machines"]
                            .as_array()
                            .into_iter()
                            .flatten()
                            .filter(|machine| machine["temporary"] != true)
                            .filter_map(|machine| machine["name"].as_str().map(str::to_owned))
                            .collect::<Vec<_>>()
                    } else {
                        Vec::new()
                    };
                    crate::ownership_transfer::schedule_delivery(
                        &core,
                        scan,
                        &peers,
                        &ownership_docs,
                    );
                }
                mods::invalidate_relations(refresh_documents, ownership_docs);
                let mut parked_changed = false;
                if parked_docs || refresh_documents || watching.is_some() {
                    mods::parked_agents_changed();
                    parked_changed = true;
                }
                if watching.is_some() || machine_list.is_some() {
                    parked_changed |= mods::publish_parked_capabilities(
                        this.documents_watching.then_some(core.as_ref()),
                        &known_machines,
                    );
                }
                if parked_changed {
                    this.refresh_snapshot_mods(cx);
                }
                if watching == Some(true) || local_document.is_some() {
                    this.documents
                        .entry(String::new())
                        .or_default()
                        .connection(true, None, None);
                }
                if let Some(result) = local_document {
                    this.documents_updated(None, vec![result], window, cx);
                    this.sync(window, cx);
                }
                let changed = machine_list.is_some()
                    && this.documents_updated(machine_list, vec![], window, cx);
                let terminals_changed = listed.is_some();
                if let Some((list, finished)) = listed {
                    let changed = finished.is_some_and(mods::publish_finished_helpers);
                    this.terminals_listed(list, window, cx);
                    if changed {
                        this.refresh_snapshot_mods(cx);
                    }
                } else if tick && machines.is_some() {
                    this.tend_terminals(false, window, cx);
                }
                if changed {
                    this.sync(window, cx);
                }
                if tick {
                    this.fit_hidden_tabs(window, cx);
                }
                let layout_changed = !layout_versions.is_empty();
                for (machine, version) in layout_versions {
                    if let Some(slot) = this.documents.get_mut(&machine) {
                        slot.observe_version(version);
                    }
                }
                if tick || refresh_documents || layout_changed {
                    this.flush_documents(refresh_documents, window, cx);
                }
                if tick || terminals_changed {
                    this.service_app_mailboxes(window, cx);
                }
                true
            }) {
                Ok(true) => {}
                Ok(false) => break,
                Err(_) => return,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[gpui::test]
    fn stream_wakes_while_maintenance_and_machine_listing_are_pending(
        cx: &mut gpui::TestAppContext,
    ) {
        let executor = cx.background_executor.clone();
        let (send_event, events) = async_channel::unbounded();
        let (send_listing, listing) = async_channel::bounded(1);
        let (out, wakes) = async_channel::unbounded();
        let mut maintenance = executor.timer(MAINTENANCE_INTERVAL);
        let mut machines = executor.spawn(async move {
            let result = listing.recv().await.unwrap();
            MachineListing {
                result: Some(result),
                delay: MACHINE_INTERVAL,
            }
        });
        executor
            .spawn(async move {
                for _ in 0..2 {
                    let wake =
                        wait(&mut maintenance, None, Some(&mut machines), Some(&events)).await;
                    out.send(wake).await.unwrap();
                }
            })
            .detach();
        cx.run_until_parked();
        assert!(wakes.is_empty());

        cx.executor().advance_clock(Duration::from_millis(100));
        send_event.try_send(Stream::Data(vec![1, 2, 3])).unwrap();
        cx.run_until_parked();
        assert!(
            matches!(wakes.try_recv(), Ok(Wake::Event(Some(Stream::Data(bytes)))) if bytes == [1, 2, 3])
        );

        send_listing.try_send(json!({"machines": []})).unwrap();
        cx.run_until_parked();
        assert!(
            matches!(wakes.try_recv(), Ok(Wake::Machines(MachineListing { result: Some(value), .. })) if value == json!({"machines": []}))
        );
    }

    #[gpui::test]
    async fn busy_stream_does_not_displace_ready_periodic_work(cx: &mut gpui::TestAppContext) {
        let (send, events) = async_channel::unbounded();
        send.try_send(Stream::Data(vec![1])).unwrap();
        let mut maintenance = Task::ready(());
        let mut machines = Task::ready(MachineListing {
            result: None,
            delay: MACHINE_INTERVAL,
        });
        assert!(matches!(
            wait(&mut maintenance, None, Some(&mut machines), Some(&events)).await,
            Wake::Maintenance
        ));
        assert_eq!(events.len(), 1);

        let mut maintenance = cx.background_executor.timer(MAINTENANCE_INTERVAL);
        assert!(matches!(
            wait(&mut maintenance, None, Some(&mut machines), Some(&events)).await,
            Wake::Machines(_)
        ));
        assert_eq!(events.len(), 1);
    }

    #[test]
    fn finished_projection_is_only_built_when_requested() {
        let lines = EventLines::new(&json!({"terminals":[
            {"address":"done/1","state":"finished","labels":{"herdr.helper-owner":"owner"}},
            {"address":"live/1","state":"live"}
        ]}));
        let (live, finished) = project(&lines, &Value::Null, &Value::Null, true);
        assert_eq!(live["terminals"][0]["address"], "live/1");
        assert_eq!(finished.unwrap()[0]["address"], "done/1");
        let (live, finished) = project(&lines, &Value::Null, &Value::Null, false);
        assert_eq!(live["terminals"][0]["address"], "live/1");
        assert!(finished.is_none());
    }

    // Run explicitly for LPT-2729; timing is evidence, not a pass/fail threshold.
    #[test]
    #[ignore]
    fn measure_finished_projection_on_same_event_stream() {
        use std::{hint::black_box, time::Instant};

        let mut records: Vec<Value> = (0..260)
            .map(|i| {
                json!({
                    "address": format!("old/{i}"), "state": "finished", "finished_ms": i,
                    "labels": {"herdr.helper-owner":"owner"}
                })
            })
            .collect();
        records.push(json!({"address":"live/1","state":"live"}));
        let snapshot = json!({"seq":1,"terminals":records});
        let events: Vec<Vec<u8>> = (2..202).map(|seq| format!("{}\n", json!({
            "method":"event","params":{"seq":seq,"type":"title","terminal":"live/1","data":{"title":seq}}
        })).into_bytes()).collect();
        let run = |always_project: bool| {
            let mut lines = EventLines::new(&snapshot);
            let mut finished = lines.finished_helpers();
            let start = Instant::now();
            for event in &events {
                let pushed = lines.push(black_box(event));
                if pushed.terminals {
                    let (live, update) = project(
                        &lines,
                        &Value::Null,
                        &Value::Null,
                        always_project || pushed.finished_helpers,
                    );
                    black_box(live);
                    if let Some(update) = update {
                        finished = update;
                    }
                }
            }
            (start.elapsed(), finished)
        };
        let mut old = Vec::new();
        let mut new = Vec::new();
        for _ in 0..9 {
            let (before, before_result) = run(true);
            let (after, after_result) = run(false);
            assert_eq!(before_result, after_result);
            old.push(before);
            new.push(after);
        }
        old.sort();
        new.sort();
        eprintln!(
            "200 events, 261 rows, 9 repetitions: old median {:?}, new median {:?}",
            old[4], new[4]
        );
    }

    #[test]
    fn drain_combines_split_frames_and_keeps_backlog_bounded() {
        let mut lines = EventLines::new(&json!({"seq": 1, "terminals": []}));
        let (send, events) = async_channel::unbounded();
        let first = br#"{"method":"event","params":{"seq":2,"type":"cre"#;
        let mut second =
            br#"ated","terminal":"t1","data":{"address":"t1","state":"live"}}}"#.to_vec();
        second.push(b'\n');
        send.try_send(Stream::Data(second.clone())).unwrap();
        for _ in 2..MAX_BATCH_FRAMES {
            send.try_send(Stream::Data(b"\n".to_vec())).unwrap();
        }
        send.try_send(Stream::Lost).unwrap();

        let mut credit = Vec::new();
        let (pushed, closed) = drain(
            Some(Stream::Data(first.to_vec())),
            &events,
            &mut lines,
            |n| credit.push(n),
        );
        assert!(pushed.terminals);
        assert!(!pushed.docs);
        assert!(!closed);
        assert_eq!(lines.live()["terminals"][0]["address"], "t1");
        assert_eq!(credit.len(), MAX_BATCH_FRAMES);
        assert_eq!(&credit[..2], &[first.len(), second.len()]);

        let (pushed, closed) = drain(events.try_recv().ok(), &events, &mut lines, |_| {
            panic!("lost frame has no credit")
        });
        assert!(pushed.docs && closed);
        assert!(!pushed.terminals);
    }
}
