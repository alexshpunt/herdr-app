import { readFile } from 'node:fs/promises';

export const STARTUP_IDLE_MS = 10_000;
const SAMPLE_MS = 1_000;

/**
 * Supervise one in-flight handoff. A failed sampler falls back to the original
 * ten-second budget from the IPC start; it is never evidence of progress.
 * The expiry timer remains independent of potentially stalled process reads.
 */
export function supervisePiHandoff({ baseline, now, sample, onTimeout, setTimer = setTimeout, clearTimer = clearTimeout }) {
  const started = now();
  const watch = createPiWatchdog({ pid: baseline.pid, start: baseline.start, now: started });
  watch.observe(baseline, started);
  let stopped = false, sampling = false, timer;

  function stop() {
    stopped = true;
    if (timer !== undefined) clearTimer(timer);
  }

  function fail(reason) {
    if (stopped) return;
    stop();
    onTimeout(reason);
  }

  function tick() {
    if (stopped) return;
    const time = now();
    const result = watch.check(time);
    if (result !== 'waiting') return fail(result);
    timer = setTimer(tick, SAMPLE_MS);
    if (sampling) return;
    sampling = true;
    Promise.resolve().then(sample).then(value => {
      if (stopped) return;
      const current = now();
      const state = watch.observe(value, current);
      if (state === 'unavailable') {
        stop();
        const remaining = Math.max(0, STARTUP_IDLE_MS - (current - started));
        stopped = false;
        timer = setTimer(() => fail('unavailable'), remaining);
      } else if (state !== 'waiting') fail(state);
    }, () => {
      if (stopped) return;
      stop();
      const remaining = Math.max(0, STARTUP_IDLE_MS - (now() - started));
      stopped = false;
      timer = setTimer(() => fail('unavailable'), remaining);
    }).finally(() => { sampling = false; });
  }

  timer = setTimer(tick, SAMPLE_MS);
  return { stop };
}

/**
 * Track one process identity from IPC start. Times are monotonic milliseconds,
 * supplied by the caller. Observe promptly and call check even if sampling hangs.
 * CPU and process I/O are startup-only liveness proxies: Pi's synchronous
 * initialization emits no progress events. They are not history progress;
 * this supervisor ends with the Pi IPC request, before broker history transfer.
 * output() accepts only output independently attributed to this same process.
 * Terminal outcomes are sticky. This object does not cancel the IPC itself.
 */
export function createPiWatchdog({ pid, start, now }) {
  if (!Number.isSafeInteger(pid) || pid < 1 || typeof start !== 'string' || !start || !Number.isFinite(now)) {
    throw new TypeError('Expected a PID, process start identity and monotonic start time');
  }
  let lastTime = now, lastActivity = now, lastCpu, lastRead, lastWrite, outcome = 'waiting';

  function check(time) {
    if (!Number.isFinite(time) || time < lastTime) throw new RangeError('Watchdog time must be monotonic');
    lastTime = time;
    if (outcome !== 'waiting') return outcome;
    if (time - lastActivity >= STARTUP_IDLE_MS) outcome = 'idle';
    return outcome;
  }

  return {
    check,
    output(time) {
      if (check(time) === 'waiting') lastActivity = time;
      return outcome;
    },
    observe(sample, time) {
      if (check(time) !== 'waiting') return outcome;
      if (['exited', 'unavailable', 'reused'].includes(sample?.state)) return outcome = sample.state;
      if (sample?.state !== 'live' || sample.pid !== pid || typeof sample.start !== 'string'
          || ['cpu', 'rchar', 'wchar'].some(key => typeof sample[key] !== 'bigint' || sample[key] < 0n)) {
        return outcome = 'unavailable';
      }
      if (sample.start !== start) return outcome = 'reused';
      if ((lastCpu !== undefined && sample.cpu > lastCpu)
          || (lastRead !== undefined && sample.rchar > lastRead)
          || (lastWrite !== undefined && sample.wchar > lastWrite)) lastActivity = time;
      if (lastCpu === undefined || sample.cpu > lastCpu) lastCpu = sample.cpu;
      if (lastRead === undefined || sample.rchar > lastRead) lastRead = sample.rchar;
      if (lastWrite === undefined || sample.wchar > lastWrite) lastWrite = sample.wchar;
      return outcome;
    },
  };
}

/** Sample Linux procfs without opening or reading the process's terminal. */
export async function sampleLinuxProcess(pid, read = readFile) {
  if (!Number.isSafeInteger(pid) || pid < 1) throw new TypeError('Invalid PID');
  async function stat() {
    let value;
    try { value = await read(`/proc/${pid}/stat`, 'utf8'); }
    catch (error) {
      if (error?.code !== 'ENOENT') return { state: 'unavailable' };
      try { await read('/proc/self/stat', 'utf8'); return { state: 'exited' }; }
      catch { return { state: 'unavailable' }; }
    }
    if (typeof value !== 'string') return { state: 'unavailable' };
    const close = value.lastIndexOf(')');
    if (!value.startsWith(`${pid} (`) || close < 0 || value[close + 1] !== ' ') return { state: 'unavailable' };
    const fields = value.slice(close + 2).trim().split(/\s+/u);
    if (['Z', 'X', 'x'].includes(fields[0])) return { state: 'exited' };
    const [user, system, start] = [fields[11], fields[12], fields[19]];
    if (![user, system, start].every(part => /^[0-9]+$/u.test(part ?? ''))) return { state: 'unavailable' };
    return { state: 'live', pid, start, cpu: BigInt(user) + BigInt(system) };
  }
  const before = await stat();
  if (before.state !== 'live') return before;
  let io;
  try { io = await read(`/proc/${pid}/io`, 'utf8'); }
  catch {
    const after = await stat();
    if (after.state !== 'live') return after;
    return after.start === before.start ? { state: 'unavailable' } : { state: 'reused' };
  }
  const rchar = /^rchar:\s*([0-9]+)\s*$/mu.exec(io)?.[1];
  const wchar = /^wchar:\s*([0-9]+)\s*$/mu.exec(io)?.[1];
  if (rchar === undefined || wchar === undefined) return { state: 'unavailable' };
  const after = await stat();
  if (after.state !== 'live') return after;
  if (after.start !== before.start) return { state: 'reused' };
  return { ...after, rchar: BigInt(rchar), wchar: BigInt(wchar) };
}
