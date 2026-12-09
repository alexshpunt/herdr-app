//! Persists script render deadline events even when the GUI has no stdout.

use std::fs::{self, OpenOptions};
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::sync::mpsc;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use serde_json::{Map, Value};
use tracing::field::{Field, Visit};
use tracing::{Event, Metadata, Subscriber};
use tracing_subscriber::filter::filter_fn;
use tracing_subscriber::layer::{Context, Layer};

const TARGET: &str = herdr_shell::metrics::RENDER_INTERRUPT_TARGET;
const MAX_LOG_BYTES: u64 = 64 * 1024;
const QUEUE_LIMIT: usize = 64;
type Record = Map<String, Value>;

pub(crate) fn layer<S>(home: PathBuf, started: Instant) -> impl Layer<S>
where
    S: Subscriber + for<'span> tracing_subscriber::registry::LookupSpan<'span>,
{
    RenderInterruptLog::new(home, started).with_filter(filter_fn(is_render_interrupt))
}

fn is_render_interrupt(metadata: &Metadata<'_>) -> bool {
    metadata.target() == TARGET
}

struct RenderInterruptLog {
    home: PathBuf,
    started: Instant,
    writer: OnceLock<Option<mpsc::SyncSender<Record>>>,
}

impl RenderInterruptLog {
    fn new(home: PathBuf, started: Instant) -> Self {
        Self {
            home,
            started,
            writer: OnceLock::new(),
        }
    }
}

impl<S: Subscriber> Layer<S> for RenderInterruptLog {
    fn on_event(&self, event: &Event<'_>, _: Context<'_, S>) {
        let mut fields = Fields(Map::new());
        event.record(&mut fields);
        let record = &mut fields.0;
        let time = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default();
        record.insert("unix_ms".into(), (time.as_millis() as u64).into());
        record.insert("pid".into(), std::process::id().into());
        record.insert(
            "app_uptime_ms".into(),
            (self.started.elapsed().as_millis() as u64).into(),
        );
        #[cfg(windows)]
        if let Some(bytes) = available_physical_bytes() {
            record.insert("available_physical_bytes".into(), bytes.into());
        }

        // The VM stopped on the UI thread, possibly because of paging. Do not
        // send that thread to disk before giving it a chance to draw again.
        if let Some(writer) = self.writer.get_or_init(|| start_writer(self.home.clone())) {
            let _ = writer.try_send(fields.0);
        }
    }
}

struct Fields(Record);

impl Visit for Fields {
    fn record_u64(&mut self, field: &Field, value: u64) {
        self.0.insert(field.name().into(), value.into());
    }

    fn record_str(&mut self, field: &Field, value: &str) {
        self.0.insert(field.name().into(), value.into());
    }

    fn record_debug(&mut self, _: &Field, _: &dyn std::fmt::Debug) {}
}

#[cfg(windows)]
fn available_physical_bytes() -> Option<u64> {
    use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};

    let mut status = MEMORYSTATUSEX {
        dwLength: size_of::<MEMORYSTATUSEX>() as u32,
        ..Default::default()
    };
    // SAFETY: status is writable and its length matches the Win32 structure.
    (unsafe { GlobalMemoryStatusEx(&mut status) } != 0).then_some(status.ullAvailPhys)
}

fn start_writer(home: PathBuf) -> Option<mpsc::SyncSender<Record>> {
    let (writer, pending) = mpsc::sync_channel(QUEUE_LIMIT);
    std::thread::Builder::new()
        .name("render-interrupt-log".into())
        .spawn(move || {
            let current = home.join("render-interrupts.log");
            let previous = home.join("render-interrupts.log.1");
            let mut reported_error = false;
            for record in pending {
                if let Err(error) = write_record(&current, &previous, &record)
                    && !reported_error
                {
                    tracing::warn!(%error, "Could not persist a script render interruption");
                    reported_error = true;
                }
            }
        })
        .ok()?;
    Some(writer)
}

fn write_record(current: &Path, previous: &Path, record: &Record) -> io::Result<()> {
    let mut json = serde_json::to_vec(record)?;
    json.push(b'\n');
    append(current, previous, &json)
}

fn append(current: &Path, previous: &Path, line: &[u8]) -> io::Result<()> {
    let size = line.len() as u64;
    if size > MAX_LOG_BYTES {
        return Err(io::Error::other(
            "render interrupt record exceeds the log size",
        ));
    }
    match fs::metadata(current) {
        Ok(metadata) if metadata.len() > MAX_LOG_BYTES - size => fs::rename(current, previous)?,
        Ok(_) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error),
    }
    OpenOptions::new()
        .create(true)
        .append(true)
        .open(current)?
        .write_all(line)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tracing_subscriber::prelude::*;

    #[test]
    fn only_render_interrupts_reach_the_log_queue() {
        let log = RenderInterruptLog::new(PathBuf::new(), Instant::now());
        let (sender, receiver) = mpsc::sync_channel(2);
        assert!(log.writer.set(Some(sender)).is_ok());
        let subscriber =
            tracing_subscriber::registry().with(log.with_filter(filter_fn(is_render_interrupt)));
        tracing::subscriber::with_default(subscriber, || {
            tracing::warn!("unrelated warning");
            tracing::warn!(target: TARGET, phase = "render", mod_id = "example", view_id = 14_u64,
                budget_us = 50_000_u64, cpu_us = 2_000_u64, wall_us = 501_000_u64, reason = "wall_cap",
                "Script render deadline interrupted");
        });

        let event = receiver.try_recv().unwrap();
        assert_eq!(event["phase"], "render");
        assert_eq!(event["mod_id"], "example");
        assert_eq!(event["view_id"], 14);
        assert_eq!(event["budget_us"], 50_000);
        assert_eq!(event["cpu_us"], 2_000);
        assert_eq!(event["wall_us"], 501_000);
        assert_eq!(event["reason"], "wall_cap");
        assert!(event["unix_ms"].as_u64().unwrap() > 0);
        assert!(event["app_uptime_ms"].is_u64());
        assert!(receiver.try_recv().is_err());
    }

    #[test]
    fn render_interrupt_log_retains_only_the_current_and_previous_files() {
        let root = std::env::temp_dir().join(format!(
            "herdr-render-interrupt-test-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir(&root).unwrap();
        let current = root.join("render-interrupts.log");
        let previous = root.join("render-interrupts.log.1");
        let mut line = vec![b'x'; MAX_LOG_BYTES as usize];
        *line.last_mut().unwrap() = b'\n';
        for marker in [b'a', b'b', b'c'] {
            line[0] = marker;
            append(&current, &previous, &line).unwrap();
        }
        assert_eq!(fs::read(&previous).unwrap()[0], b'b');
        assert_eq!(fs::read(&current).unwrap()[0], b'c');
        assert_eq!(fs::metadata(&previous).unwrap().len(), MAX_LOG_BYTES);
        assert_eq!(fs::metadata(&current).unwrap().len(), MAX_LOG_BYTES);
        assert_eq!(fs::read_dir(&root).unwrap().count(), 2);
        fs::remove_dir_all(&root).unwrap();
    }
}
