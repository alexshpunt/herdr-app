'use strict';
const fs = require('node:fs');
const { HOME, HC_SESSION, PI_OFFLINE } = process.env;
const [slot, title] = process.argv.slice(2);
if (PI_OFFLINE !== '1' || !/^[a-z0-9][a-z0-9-]{5,31}$/.test(HC_SESSION || '') ||
    HOME !== `/home/user/.tmp/herdr-stand/runs/run-${HC_SESSION}/home` ||
    !/^[a-z0-9]{1,12}$/.test(slot || '') || !/^[A-Za-z0-9 ]{1,32}$/.test(title || '')) process.exit(70);

process.stdout.write(`\x1b]0;π - ${title} - Workbench\x07Inert view switch fixture\r\n`);
let last;
function report() {
  const state = fs.existsSync(`${HOME}/.${slot}-state`)
    ? fs.readFileSync(`${HOME}/.${slot}-state`, 'utf8').trim() : 'idle';
  if (!['working', 'idle', 'blocked'].includes(state)) process.exit(64);
  if (state === last) return;
  process.stdout.write(`\x1b]7501;state=${state}:app=pi\x1b\\`);
  last = state;
}
report();
process.stdin.resume();
setInterval(report, 200);
