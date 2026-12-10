import { readFileSync } from 'node:fs';

const [file, markerId, expected] = process.argv.slice(2);
const entries = readFileSync(file, 'utf8').split('\n').filter(Boolean).map(line => JSON.parse(line));
const messages = entries.filter(entry => entry.type === 'message');
const text = message => typeof message.content === 'string' ? message.content
  : message.content.filter(block => block.type === 'text').map(block => block.text).join('');
const prompts = messages.filter(entry => entry.message.role === 'user' && text(entry.message) === 'Send the lantern');
const replies = messages.filter(entry => entry.message.role === 'assistant' && text(entry.message) === 'Lantern reply confirmed');
if (expected === 'no') {
  if (prompts.length || replies.length) throw new Error('Unexpected synthetic exchange');
} else if (expected === 'yes') {
  const parents = new Map(entries.map(entry => [entry.id, entry.parentId]));
  function descends(entry, ancestor) {
    const seen = new Set();
    for (let parent = entry.parentId; parent && !seen.has(parent); parent = parents.get(parent)) {
      if (parent === ancestor) return true;
      seen.add(parent);
    }
    return false;
  }
  if (prompts.length !== 1 || replies.length !== 1 || !descends(prompts[0], markerId) || !descends(replies[0], prompts[0].id)) {
    throw new Error('Expected one synthetic prompt and reply on the saved branch');
  }
} else throw new Error('Expected no or yes');
