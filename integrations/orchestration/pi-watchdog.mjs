import { readFile } from 'node:fs/promises';

const IDLE_MS = 10_000;
const ABSOLUTE_MS = 90_000;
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
        const remaining = Math.max(0, IDLE_MS - (current - started));
        stopped = false;
        timer = setTimer(() => fail('unavailable'), remaining);
      } else if (state !== 'waiting') fail(state);
    }, () => {
      if (stopped) return;
      stop();
      const remaining = Math.max(0, IDLE_MS - (now() - started));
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
 * output() is only for output independently attributed to this same process;
 * neither CPU nor output implies that the handoff is making useful progress.
 * Terminal outcomes are sticky. This object does not cancel the IPC itself.
 */
export function createPiWatchdog({ pid, start, now }) {
  if (!Number.isSafeInteger(pid) || pid < 1 || typeof start !== 'string' || !start || !Number.isFinite(now)) {
    throw new TypeError('Expected a PID, process start identity and monotonic start time');
  }
  const started = now;
  let lastTime = now, lastActivity = now, lastCpu, outcome = 'waiting';

  function check(time) {
    if (!Number.isFinite(time) || time < lastTime) throw new RangeError('Watchdog time must be monotonic');
    lastTime = time;
    if (outcome !== 'waiting') return outcome;
    if (time - started >= ABSOLUTE_MS) outcome = 'absolute';
    else if (time - lastActivity >= IDLE_MS) outcome = 'idle';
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
      if (sample?.state === 'exited' || sample?.state === 'unavailable') return outcome = sample.state;
      if (sample?.state !== 'live' || sample.pid !== pid || typeof sample.start !== 'string' || typeof sample.cpu !== 'bigint' || sample.cpu < 0n) {
        return outcome = 'unavailable';
      }
      if (sample.start !== start) return outcome = 'reused';
      if (lastCpu !== undefined && sample.cpu > lastCpu) lastActivity = time;
      if (lastCpu === undefined || sample.cpu > lastCpu) lastCpu = sample.cpu;
      return outcome;
    },
  };
}

/** Sample Linux procfs without opening or reading the process's terminal. */
export async function sampleLinuxProcess(pid, read = readFile) {
  if (!Number.isSafeInteger(pid) || pid < 1) throw new TypeError('Invalid PID');
  let stat;
  try { stat = await read(`/proc/${pid}/stat`, 'utf8'); }
  catch (error) {
    if (error?.code !== 'ENOENT') return { state: 'unavailable' };
    // ENOENT can also mean procfs itself is unavailable.
    try { await read('/proc/self/stat', 'utf8'); return { state: 'exited' }; }
    catch { return { state: 'unavailable' }; }
  }
  if (typeof stat !== 'string') return { state: 'unavailable' };
  const close = stat.lastIndexOf(')');
  if (!stat.startsWith(`${pid} (`) || close < 0 || stat[close + 1] !== ' ') return { state: 'unavailable' };
  const fields = stat.slice(close + 2).trim().split(/\s+/u);
  if (fields[0] === 'Z' || fields[0] === 'X' || fields[0] === 'x') return { state: 'exited' };
  const [user, system, start] = [fields[11], fields[12], fields[19]];
  if (!/^[0-9]+$/u.test(user ?? '') || !/^[0-9]+$/u.test(system ?? '') || !/^[0-9]+$/u.test(start ?? '')) return { state: 'unavailable' };
  return { state: 'live', pid, start, cpu: BigInt(user) + BigInt(system) };
}
