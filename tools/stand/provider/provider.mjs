import http from 'node:http';
import { readFile } from 'node:fs/promises';
import { pathToFileURL } from 'node:url';

// A generated large session is about 82 MB before request serialization.
const MAX_REQUEST_BYTES = 128 * 1024 * 1024;

/** Validate a finite sequence of assistant replies before opening a port. */
export function parseScript(value) {
  if (!Array.isArray(value) || value.length === 0) throw new Error('Script must be a non-empty array');
  return value.map((reply, index) => {
    if (!reply || typeof reply !== 'object' || Array.isArray(reply)) throw new Error(`Invalid reply ${index}`);
    const { text, toolCalls } = reply;
    if (text !== undefined && typeof text !== 'string') throw new Error(`Invalid text in reply ${index}`);
    if (toolCalls !== undefined && (!Array.isArray(toolCalls) || toolCalls.length === 0)) throw new Error(`Invalid toolCalls in reply ${index}`);
    if (text === undefined && toolCalls === undefined) throw new Error(`Empty reply ${index}`);
    const calls = toolCalls?.map((call, callIndex) => {
      if (!call || typeof call.id !== 'string' || !call.id || typeof call.name !== 'string' || !call.name || !call.arguments || typeof call.arguments !== 'object' || Array.isArray(call.arguments)) {
        throw new Error(`Invalid tool call ${callIndex} in reply ${index}`);
      }
      return { id: call.id, name: call.name, arguments: JSON.stringify(call.arguments) };
    });
    return { text, toolCalls: calls };
  });
}

/** Produce OpenAI chat completion chunks for one scripted reply. */
export function completionChunks(reply, model, sequence) {
  const base = { id: `stand-${sequence}`, object: 'chat.completion.chunk', created: 0, model };
  const chunk = (delta, finish_reason = null) => ({ ...base, choices: [{ index: 0, delta, finish_reason }] });
  const chunks = [chunk({ role: 'assistant' })];
  if (reply.text !== undefined) chunks.push(chunk({ content: reply.text }));
  for (const [index, call] of (reply.toolCalls ?? []).entries()) {
    chunks.push(chunk({ tool_calls: [{ index, id: call.id, type: 'function', function: { name: call.name, arguments: call.arguments } }] }));
  }
  chunks.push(chunk({}, reply.toolCalls ? 'tool_calls' : 'stop'));
  chunks.push({ ...base, choices: [], usage: { prompt_tokens: 0, completion_tokens: 0, total_tokens: 0 } });
  return chunks;
}

function sendError(response, status, message) {
  response.writeHead(status, { 'content-type': 'application/json' });
  response.end(JSON.stringify({ error: { message, type: 'invalid_request_error' } }));
}

async function readRequest(request) {
  let size = 0;
  const chunks = [];
  for await (const chunk of request) {
    size += chunk.length;
    if (size > MAX_REQUEST_BYTES) throw new Error('Request too large');
    chunks.push(chunk);
  }
  const body = JSON.parse(Buffer.concat(chunks).toString('utf8'));
  if (!body || typeof body.model !== 'string' || !Array.isArray(body.messages) || body.stream !== true) throw new Error('Expected model, messages, and stream=true');
  return body;
}

/** Start one isolated provider bound exclusively to IPv4 loopback. */
export async function startProvider(script, port = 0) {
  const replies = parseScript(script);
  let next = 0;
  const server = http.createServer(async (request, response) => {
    if (request.method !== 'POST' || request.url !== '/v1/chat/completions') return sendError(response, 404, 'Not found');
    let body;
    try { body = await readRequest(request); } catch { return sendError(response, 400, 'Invalid request'); }
    if (next === replies.length) return sendError(response, 409, 'Script exhausted');
    const sequence = next++;
    response.writeHead(200, { 'content-type': 'text/event-stream', 'cache-control': 'no-cache', connection: 'close' });
    for (const chunk of completionChunks(replies[sequence], body.model, sequence)) response.write(`data: ${JSON.stringify(chunk)}\n\n`);
    response.end('data: [DONE]\n\n');
  });
  await new Promise((resolve, reject) => {
    server.once('error', reject);
    server.listen(port, '127.0.0.1', resolve);
  });
  return { port: server.address().port, close: () => new Promise((resolve, reject) => server.close(error => error ? reject(error) : resolve())) };
}

async function main() {
  const [scriptPath, portArgument = '0'] = process.argv.slice(2);
  if (!scriptPath || !/^\d+$/.test(portArgument) || Number(portArgument) > 65535) throw new Error('Usage: node provider.mjs SCRIPT.json [PORT]');
  const provider = await startProvider(JSON.parse(await readFile(scriptPath, 'utf8')), Number(portArgument));
  console.log(JSON.stringify({ event: 'ready', port: provider.port, baseUrl: `http://127.0.0.1:${provider.port}/v1` }));
  let closing = false;
  const shutdown = async () => {
    if (closing) return;
    closing = true;
    await provider.close();
    process.exit(0);
  };
  process.on('SIGINT', shutdown);
  process.on('SIGTERM', shutdown);
  process.stdin.setEncoding('utf8');
  let input = '';
  process.stdin.on('data', data => {
    input += data;
    if (input.split(/\r?\n/).includes('shutdown')) void shutdown();
  });
  process.stdin.on('end', shutdown);
  process.stdin.resume();
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  main().catch(error => { console.error(error.message); process.exitCode = 1; });
}
