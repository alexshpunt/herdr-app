'use strict';
const fs = require('node:fs');
const { resolve } = require('node:path');
const root = resolve(__dirname, '../../../../..');
const [slot, title] = process.argv.slice(2);

process.stdout.write(`\x1b]0;π - ${title} - Workbench\x07Inert view switch fixture\r\n`);
let last;
function report() {
  const state = fs.existsSync(`${root}/home/.${slot}-state`)
    ? fs.readFileSync(`${root}/home/.${slot}-state`, 'utf8').trim() : 'idle';
  if (!['working', 'idle', 'blocked'].includes(state)) process.exit(64);
  if (state === last) return;
  process.stdout.write(`\x1b]7501;state=${state}:app=pi\x1b\\`);
  last = state;
}
report();
process.stdin.resume();
setInterval(report, 200);
