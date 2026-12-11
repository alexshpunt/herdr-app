use std::collections::BTreeMap;
use std::process::Command;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use gpui::{Empty, TestAppContext, VisualTestContext};
use herdr_shell::{ScopePhase, ShellRuntime, metrics::probe_deadline, plugin::DescriptionSession};
use serde_json::Value;
use tracing_subscriber::prelude::*;

use super::*;

struct TestHome(PathBuf);

impl TestHome {
    fn new() -> Self {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path =
            std::env::temp_dir().join(format!("herdr-deadline-{}-{nonce}", std::process::id()));
        fs::create_dir(&path).unwrap();
        Self(path)
    }
}

impl Drop for TestHome {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn lines(path: impl AsRef<Path>) -> Vec<Value> {
    let raw = fs::read_to_string(path).unwrap();
    assert!(raw.ends_with('\n'));
    assert!(raw.len() as u64 <= MAX_LOG_BYTES);
    raw.lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}

#[gpui::test]
fn scoped_deadline_reasons_and_clocks_reach_the_real_log(cx: &mut TestAppContext) {
    let home = TestHome::new();
    let window = cx.add_window(|_, _| Empty);
    let mut visual = VisualTestContext::from_window(window.into(), cx);
    let (sender, worker) = start_writer(home.0.clone()).unwrap();
    let subscriber = tracing_subscriber::registry().with(interrupt_layer(sender, Instant::now()));
    tracing::subscriber::with_default(subscriber, || {
        visual.update(|window, app| {
            let ms = Duration::from_millis;
            let zero = Some(Duration::ZERO);
            let probe = |window: &mut gpui::Window, app: &mut gpui::App, phase, wall, cpu| {
                probe_deadline(window, app, phase, ms(wall), cpu)
            };
            use ScopePhase::*;
            for (phase, wall, cpu, interrupted) in [
                (Some(Render), 400, (zero, Some(ms(5))), false),
                (Some(Render), 70, (zero, Some(ms(60))), true),
                (Some(Layout), 501, (zero, Some(ms(2))), true),
                (Some(Render), 501, (zero, None), true),
                (Some(Render), 51, (None, Some(ms(50))), true),
                (Some(Render), 51, (zero, None), true),
                (Some(Event), 499, (zero, None), false),
                (Some(Event), 540, (zero, Some(ms(520))), true),
                (Some(Task), 540, (zero, Some(ms(520))), true),
                (None, 5_100, (zero, Some(ms(5_050))), true),
            ] {
                assert_eq!(probe(window, app, phase, wall, cpu), [interrupted; 2]);
            }
        });
    });
    worker.join().unwrap();

    let log = lines(home.0.join(CURRENT));
    let expected = [
        ("render", "render", "cpu", 50, 70, Some(60)),
        ("layout", "render", "wall_cap", 50, 501, Some(2)),
        ("render", "render", "wall_cap", 50, 501, None),
        ("render", "render", "cpu_clock_unavailable", 50, 51, None),
        ("render", "render", "cpu_clock_unavailable", 50, 51, None),
        ("event", "event", "cpu", 500, 540, Some(520)),
    ];
    assert_eq!(log.len(), expected.len());
    for (record, (phase, kind, reason, budget, wall, cpu)) in log.iter().zip(expected) {
        assert_eq!(record["phase"], phase);
        assert_eq!(record["budget_kind"], kind);
        assert_eq!(record["reason"], reason);
        assert_eq!(record["budget_us"], budget * 1_000);
        assert_eq!(record["wall_us"], wall * 1_000);
        assert_eq!(
            record.get("cpu_us"),
            Some(&serde_json::json!(cpu.map(|n| n * 1_000)))
        );
        assert!(record.get("mod_id").is_none());
        assert!(record.get("view_id").is_none());
        assert_eq!(record["pid"], std::process::id());
        assert!(record["unix_ms"].as_u64().unwrap() > 0);
        assert!(record["app_uptime_ms"].is_u64());
        #[cfg(windows)]
        if let Some(bytes) = record.get("available_physical_bytes") {
            assert!(bytes.is_u64());
            assert!(record["memory_sample_unix_ms"].as_u64().unwrap() > 0);
        }
    }
}

#[gpui::test]
fn an_ordinary_description_exception_does_not_create_a_deadline_log(cx: &mut TestAppContext) {
    let home = TestHome::new();
    fs::write(
        home.0.join("main.js"),
        r#"
        import { View } from 'gpui-kit';
        export default class extends View {
            render() { throw new Error('ordinary fixture error'); }
        }
    "#,
    )
    .unwrap();
    let window = cx.add_window(|_, _| Empty);
    let mut visual = VisualTestContext::from_window(window.into(), cx);
    let (sender, worker) = start_writer(home.0.clone()).unwrap();
    let subscriber = tracing_subscriber::registry().with(interrupt_layer(sender, Instant::now()));
    tracing::subscriber::with_default(subscriber, || {
        tracing::warn!("unrelated warning");
        visual.update(|window, app| {
            let runtime = ShellRuntime::new_isolated().unwrap();
            let mut view =
                DescriptionSession::load(runtime, &home.0, Default::default(), window, app)
                    .unwrap();
            let error = view.describe(window, app).unwrap_err();
            assert!(
                format!("{error:#}").contains("ordinary fixture error"),
                "{error:#}"
            );
        });
    });
    worker.join().unwrap();
    assert!(!home.0.join(CURRENT).exists());
    assert!(!home.0.join(PREVIOUS).exists());
    assert!(!home.0.join(LOCK).exists());
}

struct FixtureRoot(gpui::Entity<herdr_shell::ShellRoot>);

impl gpui::Render for FixtureRoot {
    fn render(
        &mut self,
        _: &mut gpui::Window,
        _: &mut gpui::Context<Self>,
    ) -> impl gpui::IntoElement {
        self.0.clone()
    }
}

// tracing-core 0.1.36 uses the current thread's subscriber when only one
// dispatch is registered. Another test can then register the render-failure
// callsite under its no-op default and cache Interest::never for everyone.
// Keep a second dispatch alive so callsite registration considers both.
fn keep_test_dispatch() -> tracing::Dispatch {
    tracing::Dispatch::new(tracing_subscriber::registry())
}

fn draw_fixture(cx: &mut TestAppContext, home: &TestHome, source: &str) {
    let _other_dispatch = keep_test_dispatch();
    fs::write(home.0.join("main.js"), source).unwrap();
    cx.update(herdr_shell::init);
    let runtime = ShellRuntime::new_isolated().unwrap();
    let window = cx.add_window(|_, _| Empty);
    let mut visual = VisualTestContext::from_window(window.into(), cx);
    let root = visual
        .update(|window, app| runtime.try_load(&home.0, window, app))
        .unwrap();
    visual.update(|window, app| {
        window.replace_root(app, |_, _| FixtureRoot(root));
    });
    visual.update(|window, app| window.draw(app).clear(app));
}

#[gpui::test]
fn a_view_failure_is_persisted_before_the_render_returns(cx: &mut TestAppContext) {
    let home = TestHome::new();
    let subscriber =
        tracing_subscriber::registry().with(failure_layer(home.0.clone(), Instant::now()));
    tracing::subscriber::with_default(subscriber, || {
        draw_fixture(
            cx,
            &home,
            r#"
            import { View } from 'gpui-kit';
            export default class extends View {
                render() { throw new Error('render failure fixture'); }
            }
        "#,
        );
        let log = lines(home.0.join(FAILURE_CURRENT));
        assert_eq!(log.len(), 1);
        assert!(log[0]["view_id"].is_u64());
        assert_eq!(log[0]["message_text"], "render failure fixture");
        assert!(log[0]["stack"].as_str().unwrap().contains("main.js"));
        assert_eq!(log[0]["interrupted"], false);
        assert_eq!(log[0]["banner_requested"], false);
        assert_eq!(log[0]["retry_scheduled"], false);
        assert!(log[0]["budget_us"].is_null());
        assert_eq!(log[0]["app_version"], crate::update::VERSION);
        assert!(log[0]["unix_ms"].as_u64().unwrap() > 0);
    });
}

#[gpui::test]
fn a_successful_view_does_not_open_a_failure_log(cx: &mut TestAppContext) {
    let home = TestHome::new();
    let subscriber =
        tracing_subscriber::registry().with(failure_layer(home.0.clone(), Instant::now()));
    tracing::subscriber::with_default(subscriber, || {
        draw_fixture(
            cx,
            &home,
            r#"
            import { div, View } from 'gpui-kit';
            export default class extends View { render() { return div().child('ok'); } }
        "#,
        );
        assert!(!home.0.join(FAILURE_CURRENT).exists());
        assert!(!home.0.join(LOCK).exists());
    });
}

#[gpui::test]
fn an_interrupted_view_persists_its_budget_and_cpu_wall_readings(cx: &mut TestAppContext) {
    let home = TestHome::new();
    let subscriber =
        tracing_subscriber::registry().with(failure_layer(home.0.clone(), Instant::now()));
    tracing::subscriber::with_default(subscriber, || {
        draw_fixture(
            cx,
            &home,
            r#"
            import { div, View } from 'gpui-kit';
            export default class extends View {
                init() { this.first = true; }
                render() {
                    if (this.first) { this.first = false; while (true) {} }
                    return div();
                }
            }
        "#,
        );
        let log = lines(home.0.join(FAILURE_CURRENT));
        assert_eq!(log.len(), 1);
        assert!(log[0]["view_id"].is_u64());
        assert_eq!(log[0]["interrupted"], true);
        assert_eq!(log[0]["retry_scheduled"], true);
        assert_eq!(log[0]["budget_kind"], "render");
        assert_eq!(log[0]["budget_us"], 50_000);
        assert!(log[0]["wall_us"].as_u64().unwrap() > 0);
        assert!(log[0]["reason"].as_str().is_some());
        assert!(log[0]["stack"].as_str().unwrap().contains("main.js"));
    });
}

#[test]
fn large_failure_records_are_bounded_and_rotate_without_losing_json_lines() {
    let home = TestHome::new();
    let subscriber =
        tracing_subscriber::registry().with(failure_layer(home.0.clone(), Instant::now()));
    tracing::subscriber::with_default(subscriber, || {
        let huge_stack = "frame λ\n".repeat(20_000);
        for view_id in 0u64..3 {
            tracing::warn!(target: FAILURE_TARGET, view_id, message_text = "fixture", stack = huge_stack.as_str(), interrupted = true, "render failed");
        }
        let current = lines(home.0.join(FAILURE_CURRENT));
        let previous = lines(home.0.join(FAILURE_PREVIOUS));
        assert_eq!(current.last().unwrap()["view_id"], 2);
        assert_eq!(previous.last().unwrap()["view_id"], 1);
        for record in current.iter().chain(previous.iter()) {
            assert_eq!(record["truncated"], true);
            assert!(record["stack"].as_str().unwrap().starts_with("frame λ"));
        }
    });
}

#[test]
fn failure_capture_survives_callsite_registration_on_another_thread() {
    const CHILD: &str = "HERDR_FAILURE_CALLSITE_TEST_CHILD";
    if let Some(home) = std::env::var_os(CHILD) {
        fn emit() {
            tracing::warn!(target: FAILURE_TARGET, message_text = "callsite fixture", "render failed");
        }

        let home = PathBuf::from(home);
        let subscriber =
            tracing_subscriber::registry().with(failure_layer(home.clone(), Instant::now()));
        tracing::subscriber::with_default(subscriber, || {
            let _other_dispatch = keep_test_dispatch();
            // Register this callsite on a thread without a subscriber first.
            thread::spawn(emit).join().unwrap();
            assert!(!home.join(FAILURE_CURRENT).exists());
            emit();
            let log = lines(home.join(FAILURE_CURRENT));
            assert_eq!(log.len(), 1);
            assert_eq!(log[0]["message_text"], "callsite fixture");
        });
        return;
    }

    let home = TestHome::new();
    let output = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "render_interrupts::tests::failure_capture_survives_callsite_registration_on_another_thread", "--nocapture"])
        .env(CHILD, &home.0)
        .output().unwrap();
    assert!(
        output.status.success(),
        "child failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn a_log_io_failure_is_reported_once_even_when_more_renders_fail() {
    const CHILD: &str = "HERDR_FAILURE_LOG_TEST_CHILD";
    if let Some(home) = std::env::var_os(CHILD) {
        let subscriber =
            tracing_subscriber::registry().with(failure_layer(PathBuf::from(home), Instant::now()));
        tracing::subscriber::with_default(subscriber, || {
            for _ in 0..2 {
                tracing::warn!(target: FAILURE_TARGET, message_text = "fixture", "render failed");
            }
        });
        return;
    }
    let home = TestHome::new();
    let output = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "render_interrupts::tests::a_log_io_failure_is_reported_once_even_when_more_renders_fail", "--nocapture"])
        .env(CHILD, home.0.join("missing"))
        .output().unwrap();
    assert!(output.status.success());
    assert_eq!(String::from_utf8(output.stderr).unwrap().lines().count(), 1);
}

struct Console(Arc<Mutex<Vec<u8>>>);

impl io::Write for Console {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        self.0.lock().unwrap().write(data)
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[gpui::test]
fn a_full_log_queue_and_blocked_console_do_not_stall_the_callback(cx: &mut TestAppContext) {
    let home = TestHome::new();
    let window = cx.add_window(|_, _| Empty);
    let mut visual = VisualTestContext::from_window(window.into(), cx);
    let (sender, worker) = start_writer(home.0.clone()).unwrap();
    let output = Arc::new(Mutex::new(Vec::new()));
    let console = tracing_subscriber::fmt::layer()
        .with_ansi(false)
        .with_writer({
            let output = output.clone();
            move || Console(output.clone())
        })
        .with_filter(console_filter(
            format!("warn,{TARGET}=trace").parse().unwrap(),
        ));
    let subscriber = tracing_subscriber::registry()
        .with(console)
        .with(interrupt_layer(sender, Instant::now()));
    let (finished, callback) = mpsc::channel();
    let (locked, stalled) = mpsc::channel();
    let watchdog = thread::spawn({
        let home = home.0.clone();
        let output = output.clone();
        move || {
            let _disk = home_lock(&home).unwrap();
            let _console = output.lock().unwrap();
            locked.send(()).unwrap();
            let callbacks_finished = callback.recv_timeout(Duration::from_secs(5)).is_ok();
            assert!(!home.join(CURRENT).exists(), "disk lock was bypassed");
            callbacks_finished
        }
    });
    stalled.recv().unwrap();
    tracing::subscriber::with_default(subscriber, || {
        visual.update(|window, app| {
            for _ in 0..QUEUE_LIMIT * 2 {
                let ms = Duration::from_millis;
                assert_eq!(
                    probe_deadline(
                        window,
                        app,
                        Some(ScopePhase::Render),
                        ms(60),
                        (Some(ms(0)), Some(ms(55)))
                    ),
                    [true; 2]
                );
            }
        });
        // A console formatter configured to accept the diagnostic target would
        // have blocked the first deadline until the watchdog released it.
        let _ = finished.send(());
        assert!(watchdog.join().unwrap(), "an interrupt waited for a sink");
        // Only the exact target is excluded: script output still reaches fmt.
        tracing::warn!(target: "gpui_shell::script", "ordinary script console output");
    });
    worker.join().unwrap();
    let records = lines(home.0.join(CURRENT));
    assert!((QUEUE_LIMIT..=QUEUE_LIMIT + 1).contains(&records.len()));
    let output = output.lock().unwrap();
    let output = std::str::from_utf8(&output).unwrap();
    assert!(output.contains("ordinary script console output"));
    assert!(!output.contains(TARGET));
}

#[test]
fn same_home_processes_rotate_complete_json_records_under_the_cap() {
    const CHILD_HOME: &str = "HERDR_DEADLINE_TEST_CHILD_HOME";
    const RECORDS_PER_PROCESS: u64 = 300;
    if let Some(home) = std::env::var_os(CHILD_HOME) {
        let home = PathBuf::from(home);
        for seq in 0..RECORDS_PER_PROCESS {
            write_record(
                &home,
                &Record {
                    interrupt: Interrupt {
                        fields: DeadlineFields {
                            phase: "render",
                            mod_id: Some("fixture".repeat(128).into_boxed_str()),
                            view_id: Some(seq),
                            budget_kind: "render",
                            budget_us: 50_000,
                            cpu_us: Some(60_000),
                            wall_us: 70_000,
                            reason: "cpu",
                        },
                        unix_ms: unix_ms(),
                        app_uptime_ms: 0,
                    },
                    pid: std::process::id(),
                    #[cfg(windows)]
                    memory: None,
                },
            )
            .unwrap();
        }
        return;
    }

    let home = TestHome::new();
    let run_child = || {
        Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "render_interrupts::tests::same_home_processes_rotate_complete_json_records_under_the_cap"])
            .env(CHILD_HOME, &home.0)
            .spawn().unwrap()
    };
    // Start both before either can write, with distinct PIDs and file handles.
    let lock = home_lock(&home.0).unwrap();
    let mut first = run_child();
    let mut second = run_child();
    drop(lock);
    let pids = [u64::from(first.id()), u64::from(second.id())];
    let statuses = [first.wait().unwrap(), second.wait().unwrap()];
    assert!(
        statuses.iter().all(|status| status.success()),
        "{statuses:?}"
    );

    let previous = lines(home.0.join(PREVIOUS));
    let current = lines(home.0.join(CURRENT));
    assert!(!current.is_empty() && !previous.is_empty());
    assert_eq!(fs::read_dir(&home.0).unwrap().count(), 3); // Two logs and the lock.
    let mut positions = BTreeMap::new();
    for record in previous.iter().chain(&current) {
        let pid = record["pid"].as_u64().unwrap();
        assert!(pids.contains(&pid));
        assert_eq!(record["reason"], "cpu");
        assert_eq!(record["mod_id"].as_str().unwrap().len(), 896);
        let seq = record["view_id"].as_u64().unwrap();
        if let Some(last) = positions.insert(pid, seq) {
            assert_eq!(seq, last + 1, "missing or out-of-order line for {pid}");
        }
    }
    assert!(
        positions
            .values()
            .all(|&seq| seq == RECORDS_PER_PROCESS - 1)
    );
}

#[gpui::test]
fn a_single_interrupted_render_retries_without_an_external_event(cx: &mut TestAppContext) {
    let home = TestHome::new();
    fs::write(
        home.0.join("main.js"),
        r#"
        import { div, View } from 'gpui-kit';
        export default class extends View {
            init() { this.first = true; }
            render() {
                if (this.first) { this.first = false; while (true) {} }
                return div().child('recovered');
            }
        }
    "#,
    )
    .unwrap();
    cx.update(herdr_shell::init);
    let runtime = ShellRuntime::new_isolated().unwrap();
    let window = cx.add_window(|_, _| Empty);
    let mut visual = VisualTestContext::from_window(window.into(), cx);
    let root = visual
        .update(|window, app| runtime.try_load(&home.0, window, app))
        .unwrap();
    visual.update(|window, app| {
        window.replace_root(app, |_, _| FixtureRoot(root));
    });
    visual.update(|window, app| window.draw(app).clear(app));
    // The test context may already have run the scheduled retry while drawing.
    assert!((1..=2).contains(&runtime.read_metrics().script_renders()));
    visual.run_until_parked();
    visual.update(|window, app| window.draw(app).clear(app));
    assert_eq!(
        runtime.read_metrics().script_renders(),
        2,
        "interrupted view must retry without a user event"
    );
}
