//! Long-lived programs for mods (`spawnStream`): a process on this computer or on a
//! machine's core that a mod talks to line by line.
//!
//! stdout reaches the mod as it arrives, in batches of whole lines. The mod takes
//! them with `next`, and the program is only read from while less than `QUEUE_BYTES`
//! of lines wait for the mod, so a slow mod slows the program down instead of
//! growing memory. stdin takes whole lines too; `write` never blocks the UI thread.
//! Every thread that touches a pipe or the core is off the UI thread.

use serde_json::{Value, json};
use std::collections::HashMap;
use std::io::{Read, Write};
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, mpsc};
use std::time::Duration;

/// What one read of a pipe takes.
const CHUNK: usize = 64 * 1024;
/// The longest line; a program that prints a longer one is stopped.
pub const MAX_LINE: usize = 16 << 20;
/// Lines the program may have printed that the mod has not taken yet.
const QUEUE_BYTES: usize = 8 << 20;
/// Lines the mod may have written that the program has not read yet.
const STDIN_LIMIT: usize = 32 << 20;
/// The end of stderr, kept for `onExit`.
const STDERR_TAIL: usize = 16 << 10;
/// Streams one mod copy may have open.
const PER_COPY: usize = 8;
/// What one `next` hands the mod at most (a longer line comes alone).
const BATCH_BYTES: usize = 256 << 10;

/// The JavaScript half of the `herdr` module: `spawnStream`, over `_streamOpen`,
/// `_streamNext`, `_streamWrite` and `_streamKill`, which sit in the same module.
pub const SCRIPT: &str = r#"
export function spawnStream(command, args, options) {
  if (typeof command !== "string" || command === "") throw new TypeError("spawnStream: command must be a string");
  const id = _streamOpen(command, (args ?? []).map(String), options ?? {});
  const lineHandlers = [];
  const exitHandlers = [];
  let started = false;
  let exit = null;
  let delivered = false;
  const fail = (what, error) => { try { globalThis.console?.error?.("spawnStream " + what + " threw:", error); } catch (_) {} };
  const finish = () => {
    delivered = true;
    for (const handler of exitHandlers.slice()) { try { handler(exit); } catch (error) { fail("onExit", error); } }
  };
  const pump = async () => {
    for (;;) {
      let batch = null;
      try { batch = await _streamNext(id); }
      catch (error) { exit = { code: null, signal: null, stderr: "", killed: false, error: String(error?.message ?? error) }; }
      if (batch) {
        for (const line of batch.lines) {
          for (const handler of lineHandlers.slice()) { try { handler(line); } catch (error) { fail("onLine", error); } }
        }
        if (batch.exit) exit = batch.exit;
      }
      if (exit) { finish(); return; }
    }
  };
  const start = () => { if (!started) { started = true; Promise.resolve().then(pump); } };
  const remove = (list, handler) => () => { const at = list.indexOf(handler); if (at >= 0) list.splice(at, 1); };
  return {
    onLine(handler) {
      if (typeof handler !== "function") throw new TypeError("onLine: a function is expected");
      lineHandlers.push(handler);
      start();
      return remove(lineHandlers, handler);
    },
    onExit(handler) {
      if (typeof handler !== "function") throw new TypeError("onExit: a function is expected");
      if (delivered) { Promise.resolve().then(() => { try { handler(exit); } catch (error) { fail("onExit", error); } }); return () => {}; }
      exitHandlers.push(handler);
      start();
      return remove(exitHandlers, handler);
    },
    write(line) { _streamWrite(id, String(line)); },
    kill() { _streamKill(id); },
  };
}
"#;

/// What the mod takes next.
pub enum Event {
    /// Whole lines, and what they weigh against the queue.
    Lines { lines: Vec<String>, weight: usize },
    /// The program ended (once, last): `code`, `signal`, `stderr`, `killed`, `error`.
    Exit(Value),
}

/// Bytes of lines waiting for the mod; the reader waits while there are too many.
struct Queue {
    pending: Mutex<usize>,
    freed: Condvar,
}

impl Queue {
    fn wait_room(&self, closed: &AtomicBool) {
        let mut pending = self.pending.lock().unwrap();
        while *pending >= QUEUE_BYTES && !closed.load(Ordering::Relaxed) {
            pending = self
                .freed
                .wait_timeout(pending, Duration::from_millis(50))
                .unwrap()
                .0;
        }
    }

    fn add(&self, n: usize) {
        *self.pending.lock().unwrap() += n;
    }

    fn release(&self, n: usize) {
        let mut pending = self.pending.lock().unwrap();
        *pending = pending.saturating_sub(n);
        self.freed.notify_all();
    }
}

/// One open stream, as the registry and the mod's calls see it.
pub struct Stream {
    pub copy: u64,
    events: async_channel::Receiver<Event>,
    queue: Arc<Queue>,
    stdin: Mutex<Option<mpsc::Sender<Vec<u8>>>>,
    stdin_queued: Arc<AtomicUsize>,
    closed: Arc<AtomicBool>,
    killer: Mutex<Option<Box<dyn Fn() + Send>>>,
}

static STREAMS: Mutex<Option<HashMap<u64, Arc<Stream>>>> = Mutex::new(None);
static NEXT: AtomicU64 = AtomicU64::new(1);

fn registry<R>(f: impl FnOnce(&mut HashMap<u64, Arc<Stream>>) -> R) -> R {
    f(STREAMS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .get_or_insert_with(HashMap::new))
}

fn find(id: u64) -> Result<Arc<Stream>, String> {
    registry(|streams| streams.get(&id).cloned()).ok_or_else(|| "this stream has ended".to_owned())
}

impl Stream {
    fn stop(&self) {
        self.closed.store(true, Ordering::Relaxed);
        if let Some(kill) = self.killer.lock().unwrap().take() {
            kill();
        }
        self.queue.freed.notify_all();
    }
}

/// Where a program runs: this computer, or a machine's core.
pub struct Spec {
    pub command: String,
    pub args: Vec<String>,
    pub cwd: Option<String>,
    pub on: Option<String>,
    /// Where `cwd` starts when the mod gave none.
    pub home: PathBuf,
}

/// Opens a stream for mod copy `copy`; the program starts on a thread of its own.
pub fn open(copy: u64, spec: Spec) -> Result<u64, String> {
    if registry(|streams| streams.values().filter(|s| s.copy == copy).count()) >= PER_COPY {
        return Err(format!(
            "a mod may keep {PER_COPY} streams open; kill one first"
        ));
    }
    let id = NEXT.fetch_add(1, Ordering::Relaxed);
    let (events_tx, events) = async_channel::unbounded();
    let (stdin_tx, stdin_rx) = mpsc::channel::<Vec<u8>>();
    let stream = Arc::new(Stream {
        copy,
        events,
        queue: Arc::new(Queue {
            pending: Mutex::new(0),
            freed: Condvar::new(),
        }),
        stdin: Mutex::new(Some(stdin_tx)),
        stdin_queued: Arc::new(AtomicUsize::new(0)),
        closed: Arc::new(AtomicBool::new(false)),
        killer: Mutex::new(None),
    });
    registry(|streams| streams.insert(id, stream.clone()));
    let run = Run {
        stream,
        events: events_tx,
    };
    std::thread::Builder::new()
        .name("mod-stream".into())
        .spawn(move || match spec.on.clone() {
            Some(machine) => run.remote(machine, spec, stdin_rx),
            None => run.local(spec, stdin_rx),
        })
        .map_err(|e| format!("cannot start a thread: {e}"))?;
    Ok(id)
}

/// The next lines, or the end: `{ lines: [...], exit: null | {...} }`.
pub fn next(
    id: u64,
) -> Result<impl std::future::Future<Output = Result<Value, String>> + Send + 'static, String> {
    let stream = find(id)?;
    Ok(async move {
        let mut lines: Vec<String> = Vec::new();
        let mut weight = 0;
        let mut exit = None;
        match stream.events.recv().await {
            Ok(Event::Lines {
                lines: more,
                weight: w,
            }) => {
                lines = more;
                weight = w;
                // Whatever else is ready comes along, up to a batch.
                while weight < BATCH_BYTES {
                    match stream.events.try_recv() {
                        Ok(Event::Lines {
                            lines: more,
                            weight: w,
                        }) => {
                            lines.extend(more);
                            weight += w;
                        }
                        Ok(Event::Exit(value)) => {
                            exit = Some(value);
                            break;
                        }
                        Err(_) => break,
                    }
                }
            }
            Ok(Event::Exit(value)) => exit = Some(value),
            Err(_) => {
                exit = Some(
                    json!({"code": null, "signal": null, "stderr": "", "killed": stream.closed.load(Ordering::Relaxed), "error": null}),
                )
            }
        }
        stream.queue.release(weight);
        if exit.is_some() {
            registry(|streams| streams.retain(|_, s| !Arc::ptr_eq(s, &stream)));
        }
        Ok(json!({"lines": lines, "exit": exit}))
    })
}

/// Queues one line for the program's stdin.
pub fn write(id: u64, line: &str) -> Result<(), String> {
    let stream = find(id)?;
    let mut bytes = Vec::with_capacity(line.len() + 1);
    bytes.extend_from_slice(line.as_bytes());
    bytes.push(b'\n');
    if stream.stdin_queued.load(Ordering::Relaxed) + bytes.len() > STDIN_LIMIT {
        return Err(format!(
            "the program has not read the last {} MiB written to it",
            STDIN_LIMIT >> 20
        ));
    }
    stream
        .stdin_queued
        .fetch_add(bytes.len(), Ordering::Relaxed);
    match stream.stdin.lock().unwrap().as_ref() {
        Some(tx) if tx.send(bytes).is_ok() => Ok(()),
        _ => Err("this stream has ended".to_owned()),
    }
}

/// Ends the program and everything it started. `onExit` still follows.
pub fn kill(id: u64) -> Result<(), String> {
    find(id)?.stop();
    Ok(())
}

/// Ends every stream a mod copy opened: it unloaded or reloads.
pub fn close_copy(copy: u64) {
    let mine: Vec<(u64, Arc<Stream>)> = registry(|streams| {
        let ids: Vec<u64> = streams
            .iter()
            .filter(|(_, s)| s.copy == copy)
            .map(|(id, _)| *id)
            .collect();
        ids.into_iter()
            .filter_map(|id| streams.remove(&id).map(|s| (id, s)))
            .collect()
    });
    for (_, stream) in mine {
        stream.stop();
    }
}

/// Ends every stream: the app quits.
pub fn close_all() {
    let all: Vec<Arc<Stream>> = registry(|streams| streams.drain().map(|(_, s)| s).collect());
    for stream in all {
        stream.stop();
    }
}

/// What a stream's worker thread owns.
struct Run {
    stream: Arc<Stream>,
    events: async_channel::Sender<Event>,
}

/// Cuts bytes into lines. A line ends at `\n`; a `\r` before it goes too.
#[derive(Default)]
struct Splitter {
    partial: Vec<u8>,
}

impl Splitter {
    /// Whole lines of `chunk`; `Err` when a line outgrows `MAX_LINE`.
    fn push(
        &mut self,
        mut chunk: &[u8],
        lines: &mut Vec<String>,
        weight: &mut usize,
    ) -> Result<(), ()> {
        while let Some(at) = chunk.iter().position(|b| *b == b'\n') {
            let line = if self.partial.is_empty() {
                text(&chunk[..at])
            } else {
                self.partial.extend_from_slice(&chunk[..at]);
                text(&std::mem::take(&mut self.partial))
            };
            *weight += line.len() + 32;
            lines.push(line);
            chunk = &chunk[at + 1..];
        }
        self.partial.extend_from_slice(chunk);
        if self.partial.len() > MAX_LINE {
            Err(())
        } else {
            Ok(())
        }
    }

    /// What is left when the program ends without a final newline.
    fn finish(&mut self, lines: &mut Vec<String>, weight: &mut usize) {
        if !self.partial.is_empty() {
            let line = text(&std::mem::take(&mut self.partial));
            *weight += line.len() + 32;
            lines.push(line);
        }
    }
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes.strip_suffix(b"\r").unwrap_or(bytes)).into_owned()
}

impl Run {
    /// Reads stdout through `read` (bytes, or `None` at the end) until it ends or the
    /// stream is stopped; gives each chunk back with `taken` once its lines are queued.
    /// `Err` is why it stopped early.
    fn pump(
        &self,
        mut read: impl FnMut() -> Option<Vec<u8>>,
        mut taken: impl FnMut(usize),
    ) -> Result<(), String> {
        let mut splitter = Splitter::default();
        while let Some(chunk) = read() {
            let mut lines = Vec::new();
            let mut weight = 0;
            if splitter.push(&chunk, &mut lines, &mut weight).is_err() {
                return Err(format!(
                    "the program printed a line longer than {} MiB",
                    MAX_LINE >> 20
                ));
            }
            if !lines.is_empty() {
                self.stream.queue.wait_room(&self.stream.closed);
                if self.stream.closed.load(Ordering::Relaxed) {
                    return Ok(());
                }
                self.stream.queue.add(weight);
                let _ = self.events.send_blocking(Event::Lines { lines, weight });
            }
            taken(chunk.len());
            if self.stream.closed.load(Ordering::Relaxed) {
                return Ok(());
            }
        }
        let (mut lines, mut weight) = (Vec::new(), 0);
        splitter.finish(&mut lines, &mut weight);
        if !lines.is_empty() {
            self.stream.queue.add(weight);
            let _ = self.events.send_blocking(Event::Lines { lines, weight });
        }
        Ok(())
    }

    fn exit(&self, mut info: Value) {
        info["killed"] = json!(self.stream.closed.load(Ordering::Relaxed));
        let _ = self.events.send_blocking(Event::Exit(info));
    }

    fn failed(&self, message: String) {
        self.exit(json!({"code": null, "signal": null, "stderr": "", "error": message}));
    }

    /// A program on this computer.
    fn local(self, spec: Spec, input: mpsc::Receiver<Vec<u8>>) {
        // The core may have no `hc` link beside it (a Windows zip has only herdr-core.exe).
        let program = if spec.command == "hc" {
            crate::core_bin::path()
        } else {
            PathBuf::from(&spec.command)
        };
        let mut child = match crate::spawn::detached_command(program)
            .args(&spec.args)
            .current_dir(spec.cwd.map(PathBuf::from).unwrap_or(spec.home))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
        {
            Ok(child) => child,
            Err(e) => return self.failed(format!("cannot run {}: {e}", spec.command)),
        };
        let pid = child.id();
        *self.stream.killer.lock().unwrap() = Some(Box::new(move || kill_tree(pid)));
        // stop() may have run before the killer was set.
        if self.stream.closed.load(Ordering::Relaxed) {
            kill_tree(pid);
        }
        let mut stdin = child.stdin.take().expect("piped");
        let queued = self.stream.stdin_queued.clone();
        std::thread::spawn(move || {
            for bytes in input {
                let n = bytes.len();
                if stdin
                    .write_all(&bytes)
                    .and_then(|()| stdin.flush())
                    .is_err()
                {
                    break;
                }
                queued.fetch_sub(n, Ordering::Relaxed);
            }
        });
        let tail = Arc::new(Mutex::new(Vec::<u8>::new()));
        let stderr_thread = {
            let (mut stderr, tail) = (child.stderr.take().expect("piped"), tail.clone());
            std::thread::spawn(move || {
                let mut buf = vec![0; 4096];
                while let Ok(n) = stderr.read(&mut buf) {
                    if n == 0 {
                        break;
                    }
                    let mut tail = tail.lock().unwrap();
                    tail.extend_from_slice(&buf[..n]);
                    let over = tail.len().saturating_sub(STDERR_TAIL);
                    tail.drain(..over);
                }
            })
        };
        let mut stdout = child.stdout.take().expect("piped");
        let ended = self.pump(
            || {
                let mut buf = vec![0; CHUNK];
                match stdout.read(&mut buf) {
                    Ok(n) if n > 0 => {
                        buf.truncate(n);
                        Some(buf)
                    }
                    _ => None,
                }
            },
            |_| {},
        );
        if ended.is_err() {
            kill_tree(pid);
        }
        let status = child.wait();
        // A grandchild that holds stderr open must not hold the exit back.
        for _ in 0..20 {
            if stderr_thread.is_finished() {
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        let stderr = String::from_utf8_lossy(&tail.lock().unwrap()).into_owned();
        let mut info =
            json!({"code": null, "signal": null, "stderr": stderr, "error": ended.err()});
        match status {
            Ok(status) => {
                info["code"] = json!(status.code());
                #[cfg(unix)]
                {
                    use std::os::unix::process::ExitStatusExt;
                    info["signal"] = json!(status.signal().map(signal_name));
                }
            }
            Err(e) => info["error"] = json!(e.to_string()),
        }
        self.exit(info);
    }

    /// A program on another machine, through a connection to this computer's core of its own.
    fn remote(self, machine: String, spec: Spec, input: mpsc::Receiver<Vec<u8>>) {
        let core = match crate::hc::Core::connect() {
            Ok(core) => core,
            Err(e) => return self.failed(format!("cannot reach the core: {e:#}")),
        };
        let mut argv = vec![spec.command.clone()];
        argv.extend(spec.args.iter().cloned());
        let started = match core.exec_stream(argv, spec.cwd.clone(), Some(&machine)) {
            Ok(started) => started,
            Err(e) => {
                return self.failed(format!(
                    "cannot run {} on {machine}: {}",
                    spec.command,
                    with_core_hint(&format!("{e:#}"))
                ));
            }
        };
        let channel = started.channel;
        {
            let core = core.clone();
            *self.stream.killer.lock().unwrap() = Some(Box::new(move || core.detach(channel)));
        }
        if self.stream.closed.load(Ordering::Relaxed) {
            core.detach(channel);
        }
        // stdin: what the mod wrote, within the window the core grants.
        {
            let (core, credit, closed, queued) = (
                core.clone(),
                started.stdin.clone(),
                self.stream.closed.clone(),
                self.stream.stdin_queued.clone(),
            );
            std::thread::spawn(move || {
                'lines: for bytes in input {
                    let n = bytes.len();
                    let mut rest = &bytes[..];
                    while !rest.is_empty() {
                        let Some(take) =
                            credit.take(rest.len().min(CHUNK), || closed.load(Ordering::Relaxed))
                        else {
                            break 'lines;
                        };
                        core.input(channel, &rest[..take]);
                        rest = &rest[take..];
                    }
                    queued.fetch_sub(n, Ordering::Relaxed);
                }
            });
        }
        let mut reason = Value::Null;
        let ended = self.pump(
            || loop {
                match started.stream.recv_blocking() {
                    Ok(crate::hc::Stream::Data(bytes)) => return Some(bytes),
                    Ok(crate::hc::Stream::Closed(why)) => {
                        reason = why;
                        return None;
                    }
                    Ok(crate::hc::Stream::Lost) | Err(_) => {
                        reason = json!({"code": null, "signal": null, "stderr": "", "error": "lost the connection to the core"});
                        return None;
                    }
                }
            },
            |n| core.credit(channel, n),
        );
        let mut info = if reason.is_object() {
            reason
        } else {
            json!({"code": null, "signal": null, "stderr": ""})
        };
        if let Err(e) = ended {
            core.detach(channel);
            self.stream.closed.store(true, Ordering::Relaxed);
            info["error"] = json!(e);
        } else if self.stream.closed.load(Ordering::Relaxed) {
            // The mod ended it (kill, unload): closing the channel is not a lost connection.
            info["error"] = Value::Null;
        }
        self.exit(info);
    }
}

/// What a failed `machine.exec_stream` call says, plus what to upgrade when it shows the core is
/// too old: this computer's core must know the method (herdr-core fork-18-1 or newer); the
/// machine's own core may be older when the machine is reached through a transport (`hc machine
/// add --via` or an ssh target), because the core then runs the program through it.
fn with_core_hint(message: &str) -> String {
    if message.contains("unknown method") || message.contains("exec_stream") {
        format!(
            "{message}. spawnStream with `on` needs herdr-core fork-18-1 or newer on this computer \
             (update it with the app's release installer; `hc --version` shows it). The machine's \
             own core may be older if the machine was added with a transport (`hc machine add --via` \
             or an ssh target)"
        )
    } else {
        message.to_owned()
    }
}

#[cfg(unix)]
fn signal_name(signal: i32) -> String {
    match signal {
        1 => "SIGHUP".into(),
        2 => "SIGINT".into(),
        9 => "SIGKILL".into(),
        11 => "SIGSEGV".into(),
        13 => "SIGPIPE".into(),
        15 => "SIGTERM".into(),
        n => format!("signal {n}"),
    }
}

/// Ends a program and what it started.
fn kill_tree(pid: u32) {
    #[cfg(unix)]
    // SAFETY: `detached_command` made the program a session leader, so its pid names its group.
    unsafe {
        libc::kill(-(pid as i32), libc::SIGKILL);
        libc::kill(pid as i32, libc::SIGKILL);
    }
    #[cfg(windows)]
    {
        let _ = crate::spawn::command("taskkill")
            .args(["/PID", &pid.to_string(), "/T", "/F"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_old_core_error_says_what_to_upgrade() {
        let old = with_core_hint("machine.exec_stream: unknown method");
        assert!(
            old.starts_with("machine.exec_stream: unknown method. "),
            "{old}"
        );
        assert!(old.contains("fork-18-1") && old.contains("--via"), "{old}");
        // Other failures are the core's own words.
        assert_eq!(with_core_hint("no such machine `x`"), "no such machine `x`");
    }

    /// Runs a future to its end on this thread.
    fn block_on<T>(future: impl std::future::Future<Output = T>) -> T {
        use std::task::{Context, Poll, Wake, Waker};
        struct Unpark(std::thread::Thread);
        impl Wake for Unpark {
            fn wake(self: Arc<Self>) {
                self.0.unpark();
            }
        }
        let waker = Waker::from(Arc::new(Unpark(std::thread::current())));
        let mut context = Context::from_waker(&waker);
        let mut future = std::pin::pin!(future);
        loop {
            if let Poll::Ready(value) = future.as_mut().poll(&mut context) {
                return value;
            }
            std::thread::park();
        }
    }

    fn spec(command: &str, args: &[&str]) -> Spec {
        Spec {
            command: command.into(),
            args: args.iter().map(|a| a.to_string()).collect(),
            cwd: None,
            on: None,
            home: std::env::temp_dir(),
        }
    }

    /// Everything a stream says until it ends: its lines and how it ended.
    fn drain(id: u64) -> (Vec<String>, Value) {
        let mut all = Vec::new();
        loop {
            let batch = block_on(next(id).expect("open")).expect("batch");
            all.extend(
                batch["lines"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|l| l.as_str().unwrap().to_owned()),
            );
            if !batch["exit"].is_null() {
                return (all, batch["exit"].clone());
            }
        }
    }

    #[cfg(unix)]
    #[test]
    fn lines_arrive_whole_with_the_exit_code_and_the_end_of_stderr() {
        let id = open(
            1,
            spec(
                "sh",
                &["-c", "printf 'a\\r\\nb\\n\\nlast'; echo oops >&2; exit 3"],
            ),
        )
        .unwrap();
        let (lines, exit) = drain(id);
        assert_eq!(lines, ["a", "b", "", "last"]);
        assert_eq!(exit["code"], 3);
        assert_eq!(exit["stderr"], "oops\n");
        assert_eq!(exit["killed"], false);
    }

    #[cfg(unix)]
    #[test]
    fn a_missing_program_ends_the_stream_with_an_error() {
        let id = open(2, spec("herdr_test_missing_program_1945", &[])).unwrap();
        let (lines, exit) = drain(id);
        assert!(lines.is_empty());
        assert!(
            exit["error"].as_str().unwrap().contains("cannot run"),
            "{exit}"
        );
    }

    #[cfg(unix)]
    #[test]
    fn lines_written_to_stdin_come_back_through_cat() {
        let id = open(3, spec("cat", &[])).unwrap();
        for n in 0..50 {
            write(id, &format!("line {n}")).unwrap();
        }
        let mut seen = Vec::new();
        while seen.len() < 50 {
            let batch = block_on(next(id).unwrap()).unwrap();
            seen.extend(
                batch["lines"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|l| l.as_str().unwrap().to_owned()),
            );
        }
        assert_eq!(seen[0], "line 0");
        assert_eq!(seen[49], "line 49");
        kill(id).unwrap();
        let (_, exit) = drain(id);
        assert_eq!(exit["killed"], true);
    }

    #[cfg(unix)]
    #[test]
    fn a_line_of_a_megabyte_is_one_line() {
        let id = open(
            4,
            spec(
                "sh",
                &[
                    "-c",
                    "head -c 1048576 /dev/zero | tr '\\0' x; echo; echo done",
                ],
            ),
        )
        .unwrap();
        let (lines, exit) = drain(id);
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[0].len(), 1 << 20);
        assert_eq!(lines[1], "done");
        assert_eq!(exit["code"], 0);
    }

    #[cfg(unix)]
    #[test]
    fn a_slow_reader_holds_the_program_back_instead_of_filling_memory() {
        // 64 MiB of lines against an 8 MiB queue: the program stays blocked on its pipe.
        let id = open(5, spec("sh", &["-c", "yes 0123456789012345678901234567890123456789012345678901234567890123 | head -c 67108864; echo finished > /dev/null"])).unwrap();
        std::thread::sleep(Duration::from_millis(600));
        let queued = find(id).unwrap().queue.pending.lock().map(|p| *p).unwrap();
        assert!(
            queued >= QUEUE_BYTES && queued < QUEUE_BYTES + 2 * CHUNK * 2,
            "queued {queued}"
        );
        kill(id).unwrap();
        drain(id);
    }

    #[cfg(unix)]
    #[test]
    fn killing_a_stream_ends_what_it_started() {
        let id = open(6, spec("sh", &["-c", "sleep 300 & echo started; wait"])).unwrap();
        let batch = block_on(next(id).unwrap()).unwrap();
        assert_eq!(batch["lines"][0], "started");
        close_copy(6);
        assert!(find(id).is_err(), "closing a copy forgets its streams");
    }

    #[cfg(unix)]
    #[test]
    fn a_mod_may_keep_only_so_many_streams() {
        let ids: Vec<u64> = (0..PER_COPY)
            .map(|_| open(7, spec("cat", &[])).unwrap())
            .collect();
        assert!(open(7, spec("cat", &[])).is_err());
        close_copy(7);
        assert!(ids.iter().all(|id| find(*id).is_err()));
        assert!(open(7, spec("cat", &[])).is_ok());
        close_copy(7);
    }

    #[test]
    fn a_line_past_the_limit_stops_the_program() {
        let mut splitter = Splitter::default();
        let (mut lines, mut weight) = (Vec::new(), 0);
        let chunk = vec![b'x'; CHUNK];
        let mut result = Ok(());
        for _ in 0..(MAX_LINE / CHUNK + 2) {
            result = splitter.push(&chunk, &mut lines, &mut weight);
            if result.is_err() {
                break;
            }
        }
        assert!(result.is_err());
    }

    /// A PowerShell program, for the platform the app ships on.
    #[cfg(windows)]
    fn powershell(script: &str) -> Spec {
        spec(
            "powershell",
            &["-NoProfile", "-NonInteractive", "-Command", script],
        )
    }

    #[cfg(windows)]
    #[test]
    fn windows_lines_arrive_whole_with_the_exit_code_and_the_end_of_stderr() {
        let id = open(
            11,
            powershell(
                "[Console]::Out.Write(\"a`r`nb`n`nlast\"); [Console]::Error.WriteLine('oops'); exit 3",
            ),
        )
        .unwrap();
        let (lines, exit) = drain(id);
        assert_eq!(lines, ["a", "b", "", "last"]);
        assert_eq!(exit["code"], 3);
        assert_eq!(exit["stderr"].as_str().unwrap().trim(), "oops");
        assert_eq!(exit["killed"], false);
    }

    #[cfg(windows)]
    #[test]
    fn windows_a_missing_program_ends_the_stream_with_an_error() {
        let id = open(12, spec("herdr_test_missing_program_1945", &[])).unwrap();
        let (lines, exit) = drain(id);
        assert!(lines.is_empty());
        assert!(
            exit["error"].as_str().unwrap().contains("cannot run"),
            "{exit}"
        );
    }

    #[cfg(windows)]
    #[test]
    fn windows_lines_written_to_stdin_come_back_and_kill_ends_the_program() {
        let id = open(
            13,
            powershell("while (($l = [Console]::In.ReadLine()) -ne $null) { [Console]::Out.WriteLine($l) }"),
        )
        .unwrap();
        for n in 0..50 {
            write(id, &format!("line {n}")).unwrap();
        }
        let mut seen = Vec::new();
        while seen.len() < 50 {
            let batch = block_on(next(id).unwrap()).unwrap();
            seen.extend(
                batch["lines"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|l| l.as_str().unwrap().to_owned()),
            );
        }
        assert_eq!((seen[0].as_str(), seen[49].as_str()), ("line 0", "line 49"));
        kill(id).unwrap();
        let (_, exit) = drain(id);
        assert_eq!(exit["killed"], true);
    }

    #[cfg(windows)]
    #[test]
    fn windows_a_line_of_a_megabyte_is_one_line() {
        let id = open(
            14,
            powershell("[Console]::Out.Write('x' * 1048576); [Console]::Out.WriteLine(); [Console]::Out.WriteLine('done')"),
        )
        .unwrap();
        let (lines, exit) = drain(id);
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[0].len(), 1 << 20);
        assert_eq!(lines[1], "done");
        assert_eq!(exit["code"], 0);
    }

    #[cfg(windows)]
    #[test]
    fn windows_closing_a_copy_kills_its_program() {
        let id = open(
            15,
            powershell("[Console]::Out.WriteLine('started'); Start-Sleep 300"),
        )
        .unwrap();
        let batch = block_on(next(id).unwrap()).unwrap();
        assert_eq!(batch["lines"][0], "started");
        close_copy(15);
        assert!(find(id).is_err(), "closing a copy forgets its streams");
    }
}
