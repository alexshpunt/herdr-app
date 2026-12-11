import test from 'node:test';
import assert from 'node:assert/strict';
import { createPiWatchdog, sampleLinuxProcess, supervisePiHandoff } from '../pi-watchdog.mjs';

const live = (start = '42', cpu = 0n, pid = 123, rchar = 0n, wchar = 0n) => ({ state: 'live', pid, start, cpu, rchar, wchar });
// A monotonic clock lets these tests exercise real supervision without 90s sleeps.
function clock() {
  let time = 0, id = 0;
  const timers = new Map();
  return {
    now: () => time,
    setTimer(fn, delay) { const key = ++id; timers.set(key, { at: time + delay, fn }); return key; },
    clearTimer(key) { timers.delete(key); },
    async advance(ms) {
      const target = time + ms;
      for (;;) {
        const due = [...timers.entries()].sort((a, b) => a[1].at - b[1].at)[0];
        if (!due || due[1].at > target) break;
        timers.delete(due[0]); time = due[1].at; due[1].fn();
        for (let i = 0; i < 5; i++) await Promise.resolve();
      }
      time = target;
    },
  };
}

function supervisor(sample) {
  const timer = clock(), outcomes = [];
  const watch = supervisePiHandoff({ baseline: live(), now: timer.now, sample,
    setTimer: timer.setTimer, clearTimer: timer.clearTimer, onTimeout: reason => outcomes.push(reason) });
  return { timer, outcomes, watch };
}

test('supervisor accepts continuously busy Pi beyond the old absolute limit', async () => {
  let cpu = 0n;
  const { timer, outcomes } = supervisor(() => live('42', ++cpu));
  await timer.advance(120_000);
  assert.deepEqual(outcomes, []);
});

test('process I/O alone keeps startup alive beyond the old cap and then stops at idle', async () => {
  let count = 0n, moving = true;
  const { timer, outcomes } = supervisor(() => live('42', 0n, 123, moving ? ++count : count));
  await timer.advance(120_000);
  assert.deepEqual(outcomes, []);
  moving = false;
  await timer.advance(10_000);
  assert.deepEqual(outcomes, ['idle']);
});

test('supervisor rejects an idle Pi at 10s and cannot revive it', async () => {
  const { timer, outcomes } = supervisor(() => live());
  await timer.advance(9_000);
  assert.deepEqual(outcomes, []);
  await timer.advance(1_000);
  assert.deepEqual(outcomes, ['idle']);
  await timer.advance(90_000);
  assert.deepEqual(outcomes, ['idle']);
});

test('supervisor stops on PID reuse and falls back to original 10s on unavailable sampling', async () => {
  const reused = supervisor(() => live('new-process', 1n));
  await reused.timer.advance(1_000);
  assert.deepEqual(reused.outcomes, ['reused']);
  const missing = supervisor(() => ({ state: 'unavailable' }));
  await missing.timer.advance(9_000);
  assert.deepEqual(missing.outcomes, []);
  await missing.timer.advance(1_000);
  assert.deepEqual(missing.outcomes, ['unavailable']);
});

test('a hanging sample cannot hold the timeout and stop cancels timers', async () => {
  const stuck = supervisor(() => new Promise(() => {}));
  await stuck.timer.advance(10_000);
  assert.deepEqual(stuck.outcomes, ['idle']);
  const stopped = supervisor(() => live());
  await stopped.timer.advance(1_000);
  stopped.watch.stop();
  await stopped.timer.advance(90_000);
  assert.deepEqual(stopped.outcomes, []);
});

test('CPU, process I/O, and verified output each refresh the startup idle interval', () => {
  const watch = createPiWatchdog({ pid: 123, start: '42', now: 0 });
  assert.equal(watch.observe(live(), 0), 'waiting');
  assert.equal(watch.observe(live('42', 1n), 9000), 'waiting');
  assert.equal(watch.observe(live('42', 1n, 123, 10n), 18000), 'waiting');
  assert.equal(watch.observe(live('42', 1n, 123, 10n, 10n), 27000), 'waiting');
  assert.equal(watch.output(36000), 'waiting');
  assert.equal(watch.check(45999), 'waiting');
  assert.equal(watch.check(46000), 'idle');

  const active = createPiWatchdog({ pid: 123, start: '42', now: 0 });
  for (let t = 0; t <= 120000; t += 9000) assert.equal(active.output(t), 'waiting');
});

test('late observations cannot revive an expired watchdog and terminal states are sticky', () => {
  const watch = createPiWatchdog({ pid: 123, start: '42', now: 100 });
  assert.equal(watch.observe(live('42', 100n), 10100), 'idle');
  assert.equal(watch.output(10101), 'idle');
});

test('exit, reused PID and unavailable sampling are distinct', () => {
  for (const [sample, outcome] of [[{ state: 'exited' }, 'exited'], [live('43'), 'reused'], [{ state: 'unavailable' }, 'unavailable']]) {
    const watch = createPiWatchdog({ pid: 123, start: '42', now: 0 });
    assert.equal(watch.observe(sample, 1), outcome);
    assert.equal(watch.check(2), outcome);
  }
});

test('CPU counter decrease cannot count as activity', () => {
  const watch = createPiWatchdog({ pid: 123, start: '42', now: 0 });
  watch.observe(live('42', 10n), 0);
  watch.observe(live('42', 5n), 5000);
  assert.equal(watch.check(10000), 'idle');
});

test('samples for another PID and malformed CPU do not certify liveness', () => {
  const wrongPid = createPiWatchdog({ pid: 123, start: '42', now: 0 });
  assert.equal(wrongPid.observe(live('42', 1n, 124), 1), 'unavailable');
  const malformed = createPiWatchdog({ pid: 123, start: '42', now: 0 });
  assert.equal(malformed.observe({ state: 'live', pid: 123, start: '42', cpu: -1n }, 1), 'unavailable');
});

test('Linux sampler observes this process without accessing its terminal', { skip: process.platform !== 'linux' }, async () => {
  const sample = await sampleLinuxProcess(process.pid);
  assert.equal(sample.state, 'live');
  assert.equal(sample.pid, process.pid);
  assert.match(sample.start, /^\d+$/u);
  assert.ok(sample.cpu >= 0n);
});

test('Linux sampler reads process CPU and I/O and checks identity around I/O', async () => {
  const stat = '123 (my ) pi) S 1 2 3 4 5 6 7 8 9 10 11 12 13 14 15 16 17 18 42 20';
  const read = async path => path.endsWith('/io') ? 'rchar: 123\nwchar: 456\nread_bytes: 0\n' : stat;
  assert.deepEqual(await sampleLinuxProcess(123, read), { state: 'live', pid: 123, start: '42', cpu: 23n, rchar: 123n, wchar: 456n });
  let statReads = 0;
  assert.equal((await sampleLinuxProcess(123, async path => path.endsWith('/io') ? 'rchar: 1\nwchar: 2\n' : (++statReads === 1 ? stat : stat.replace('42 20', '43 20')))).state, 'reused');
  assert.equal((await sampleLinuxProcess(123, async path => path.endsWith('/io') ? 'rchar: bad\nwchar: 2\n' : stat)).state, 'unavailable');
});

test('Linux sampler distinguishes a dead process from unavailable proc and zombie', async () => {
  const missing = Object.assign(new Error('missing'), { code: 'ENOENT' });
  assert.deepEqual(await sampleLinuxProcess(123, async path => { if (path === '/proc/self/stat') return 'self'; throw missing; }), { state: 'exited' });
  assert.deepEqual(await sampleLinuxProcess(123, async () => { throw missing; }), { state: 'unavailable' });
  assert.deepEqual(await sampleLinuxProcess(123, async () => '123 (pi) Z 0'), { state: 'exited' });
  assert.deepEqual(await sampleLinuxProcess(123, async () => 'malformed'), { state: 'unavailable' });
});
