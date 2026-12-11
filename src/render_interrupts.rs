//! Persists script view failures after the script has unwound.
//!
//! Deadline samples from inside QuickJS remain best-effort and asynchronous.
//! Actual render failures are appended synchronously to a separate rotating log;
//! an I/O failure is reported once to stderr, without blocking successful renders.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    mpsc,
};
use std::thread::{self, JoinHandle};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use serde::Serialize;
use tracing::field::{Field, Visit};
use tracing::{Event, Metadata, Subscriber};
use tracing_subscriber::EnvFilter;
use tracing_subscriber::filter::{FilterExt, filter_fn};
use tracing_subscriber::layer::{Context, Filter, Layer};
use tracing_subscriber::registry::LookupSpan;

const TARGET: &str = herdr_shell::metrics::RENDER_INTERRUPT_TARGET;
const MAX_LOG_BYTES: u64 = 64 * 1024;
const QUEUE_LIMIT: usize = 64;
const CURRENT: &str = "render-interrupts.log";
const PREVIOUS: &str = "render-interrupts.log.1";
const LOCK: &str = "render-interrupts.lock";
const FAILURE_TARGET: &str = herdr_shell::metrics::RENDER_FAILURE_TARGET;
const FAILURE_CURRENT: &str = "render-errors.log";
const FAILURE_PREVIOUS: &str = "render-errors.log.1";

pub(crate) fn layer<S>(home: PathBuf, started: Instant) -> impl Layer<S>
where
    S: Subscriber + for<'span> LookupSpan<'span>,
{
    start_writer(home)
        .ok()
        .map(|(sender, _)| interrupt_layer(sender, started))
}

pub(crate) fn failure_layer<S>(home: PathBuf, started: Instant) -> impl Layer<S>
where
    S: Subscriber + for<'span> LookupSpan<'span>,
{
    FailureLayer {
        home,
        started,
        reported_error: AtomicBool::new(false),
    }
    .with_filter(filter_fn(|metadata| metadata.target() == FAILURE_TARGET))
}

struct FailureLayer {
    home: PathBuf,
    started: Instant,
    reported_error: AtomicBool,
}

impl<S: Subscriber> Layer<S> for FailureLayer {
    fn on_event(&self, event: &Event<'_>, _: Context<'_, S>) {
        let mut fields = FailureFields::default();
        event.record(&mut fields);
        let mut record = FailureRecord {
            fields,
            unix_ms: unix_ms(),
            app_uptime_ms: self.started.elapsed().as_millis() as u64,
            pid: std::process::id(),
            app_version: crate::update::VERSION,
            truncated: false,
        };
        let result = (|| {
            let mut line = serde_json::to_vec(&record)?;
            while line.len() as u64 + 1 > MAX_LOG_BYTES {
                // A single huge exception cannot defeat rotation. Preserve as
                // much of the stack and message as fits, and mark truncation.
                record.truncated = true;
                if let Some(stack) = record.fields.stack.as_mut().filter(|s| !s.is_empty()) {
                    truncate_half(stack);
                } else if !record.fields.message_text.is_empty() {
                    truncate_half(&mut record.fields.message_text);
                } else {
                    return Err(io::Error::other("render error record exceeds log size"));
                }
                line = serde_json::to_vec(&record)?;
            }
            line.push(b'\n');
            append_to(&self.home, FAILURE_CURRENT, FAILURE_PREVIOUS, &line)
        })();
        if let Err(error) = result
            && !self.reported_error.swap(true, Ordering::Relaxed)
        {
            eprintln!("Could not persist a script render failure: {error}");
        }
    }
}

fn truncate_half(text: &mut String) {
    let mut end = text.len() / 2;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    text.truncate(end);
}

#[derive(Default, Serialize)]
struct FailureFields {
    mod_id: Option<String>,
    view_id: Option<u64>,
    message_text: String,
    stack: Option<String>,
    interrupted: bool,
    banner_requested: bool,
    retry_scheduled: bool,
    budget_kind: Option<String>,
    reason: Option<String>,
    budget_us: Option<u64>,
    cpu_us: Option<u64>,
    wall_us: Option<u64>,
}

impl Visit for FailureFields {
    fn record_u64(&mut self, field: &Field, value: u64) {
        match field.name() {
            "view_id" => self.view_id = Some(value),
            "budget_us" => self.budget_us = Some(value),
            "cpu_us" => self.cpu_us = Some(value),
            "wall_us" => self.wall_us = Some(value),
            _ => {}
        }
    }
    fn record_bool(&mut self, field: &Field, value: bool) {
        match field.name() {
            "interrupted" => self.interrupted = value,
            "banner_requested" => self.banner_requested = value,
            "retry_scheduled" => self.retry_scheduled = value,
            _ => {}
        }
    }
    fn record_str(&mut self, field: &Field, value: &str) {
        match field.name() {
            "mod_id" if value.len() <= 1024 => self.mod_id = Some(value.into()),
            "message_text" => self.message_text = value.into(),
            "stack" => self.stack = Some(value.into()),
            "budget_kind" => self.budget_kind = Some(value.into()),
            "reason" => self.reason = Some(value.into()),
            _ => {}
        }
    }
    fn record_debug(&mut self, _: &Field, _: &dyn std::fmt::Debug) {}
}

#[derive(Serialize)]
struct FailureRecord {
    #[serde(flatten)]
    fields: FailureFields,
    unix_ms: u64,
    app_uptime_ms: u64,
    pid: u32,
    app_version: &'static str,
    truncated: bool,
}

fn interrupt_layer<S>(sender: mpsc::SyncSender<Interrupt>, started: Instant) -> impl Layer<S>
where
    S: Subscriber + for<'span> LookupSpan<'span>,
{
    InterruptLayer { sender, started }.with_filter(filter_fn(is_interrupt))
}

pub(crate) fn console_filter<S>(env: EnvFilter) -> impl Filter<S>
where
    S: Subscriber + for<'span> LookupSpan<'span>,
{
    // fmt writes synchronously. An env override must not allow QuickJS's
    // interrupt handler to block on a redirected console before it unwinds.
    filter_fn(|metadata| !is_interrupt(metadata) && metadata.target() != FAILURE_TARGET).and(env)
}

fn is_interrupt(metadata: &Metadata<'_>) -> bool {
    metadata.target() == TARGET
}

struct InterruptLayer {
    sender: mpsc::SyncSender<Interrupt>,
    started: Instant,
}

impl<S: Subscriber> Layer<S> for InterruptLayer {
    fn on_event(&self, event: &Event<'_>, _: Context<'_, S>) {
        let mut fields = DeadlineFields::default();
        event.record(&mut fields);
        let _ = self.sender.try_send(Interrupt {
            fields,
            unix_ms: unix_ms(),
            app_uptime_ms: self.started.elapsed().as_millis() as u64,
        });
    }
}

#[derive(Default, Serialize)]
struct DeadlineFields {
    phase: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    mod_id: Option<Box<str>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    view_id: Option<u64>,
    budget_kind: &'static str,
    budget_us: u64,
    cpu_us: Option<u64>,
    wall_us: u64,
    reason: &'static str,
}

impl Visit for DeadlineFields {
    fn record_u64(&mut self, field: &Field, value: u64) {
        match field.name() {
            "view_id" => self.view_id = Some(value),
            "budget_us" => self.budget_us = value,
            "cpu_us" => self.cpu_us = Some(value),
            "wall_us" => self.wall_us = value,
            _ => {}
        }
    }

    fn record_str(&mut self, field: &Field, value: &str) {
        match (field.name(), value) {
            ("phase", "render") => self.phase = "render",
            ("phase", "layout") => self.phase = "layout",
            ("phase", "event") => self.phase = "event",
            ("budget_kind", "render") => self.budget_kind = "render",
            ("budget_kind", "event") => self.budget_kind = "event",
            ("reason", "cpu") => self.reason = "cpu",
            ("reason", "wall_cap") => self.reason = "wall_cap",
            ("reason", "cpu_clock_unavailable") => self.reason = "cpu_clock_unavailable",
            // The producer supplies the mod directory basename, never a path,
            // props, or exception text. Bound this sole copied string as well.
            ("mod_id", _) if value.len() <= 1024 => self.mod_id = Some(value.into()),
            _ => {}
        }
    }

    fn record_debug(&mut self, _: &Field, _: &dyn std::fmt::Debug) {}
}

#[derive(Serialize)]
struct Interrupt {
    #[serde(flatten)]
    fields: DeadlineFields,
    unix_ms: u64,
    app_uptime_ms: u64,
}

#[derive(Serialize)]
struct Record {
    #[serde(flatten)]
    interrupt: Interrupt,
    pid: u32,
    #[cfg(windows)]
    #[serde(flatten)]
    memory: Option<MemorySample>,
}

#[cfg(windows)]
#[derive(Serialize)]
struct MemorySample {
    available_physical_bytes: u64,
    memory_sample_unix_ms: u64,
}

#[cfg(windows)]
impl MemorySample {
    fn read() -> Option<Self> {
        use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};

        let mut status = MEMORYSTATUSEX {
            dwLength: size_of::<MEMORYSTATUSEX>() as u32,
            ..Default::default()
        };
        // SAFETY: status is writable and its length matches the Win32 structure.
        (unsafe { GlobalMemoryStatusEx(&mut status) } != 0).then(|| Self {
            available_physical_bytes: status.ullAvailPhys,
            memory_sample_unix_ms: unix_ms(),
        })
    }
}

fn unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

fn start_writer(home: PathBuf) -> io::Result<(mpsc::SyncSender<Interrupt>, JoinHandle<()>)> {
    let (writer, pending) = mpsc::sync_channel(QUEUE_LIMIT);
    // The thread starts alongside logging, but opens nothing until an interrupt.
    let worker = thread::Builder::new()
        .name("render-interrupt-log".into())
        .spawn(move || {
            let mut reported_error = false;
            for interrupt in pending {
                let record = Record {
                    interrupt,
                    pid: std::process::id(),
                    #[cfg(windows)]
                    memory: MemorySample::read(),
                };
                if let Err(error) = write_record(&home, &record)
                    && !reported_error
                {
                    tracing::warn!(%error, "Could not persist a script deadline interruption");
                    reported_error = true;
                }
            }
        })?;
    Ok((writer, worker))
}

fn write_record(home: &Path, record: &Record) -> io::Result<()> {
    let mut json = serde_json::to_vec(record)?;
    json.push(b'\n');
    append(home, &json)
}

fn home_lock(home: &Path) -> io::Result<File> {
    // Leave the lock file in place: deleting it could let two writers lock
    // different files under the same name. The OS releases the lock on close.
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(home.join(LOCK))?;
    file.lock()?;
    Ok(file)
}

fn append(home: &Path, line: &[u8]) -> io::Result<()> {
    append_to(home, CURRENT, PREVIOUS, line)
}

fn append_to(home: &Path, current: &str, previous: &str, line: &[u8]) -> io::Result<()> {
    let size = line.len() as u64;
    if size > MAX_LOG_BYTES {
        return Err(io::Error::other(
            "render interrupt record exceeds the log size",
        ));
    }
    let _lock = home_lock(home)?;
    let current = home.join(current);
    let len = match fs::metadata(&current) {
        Ok(metadata) if metadata.len() > MAX_LOG_BYTES - size => {
            fs::rename(&current, home.join(previous))?;
            0
        }
        Ok(metadata) => metadata.len(),
        Err(error) if error.kind() == io::ErrorKind::NotFound => 0,
        Err(error) => return Err(error),
    };
    let mut file = OpenOptions::new().create(true).append(true).open(current)?;
    if let Err(error) = file.write_all(line) {
        // Best effort: do not leave a partial line after a failed append.
        let _ = file.set_len(len);
        return Err(error);
    }
    Ok(())
}

#[cfg(test)]
mod tests;
