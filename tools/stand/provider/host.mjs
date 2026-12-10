// One fake provider per Core, owned by the stand's process group/job.
import { writeFile } from 'node:fs/promises';
import path from 'node:path';
import { startProvider } from './provider.mjs';

const [agentDir] = process.argv.slice(2);
if (!agentDir) throw new Error('Usage: node host.mjs AGENT_DIR');
const server = await startProvider([{ text: 'Lantern reply confirmed' }]);
const models = { providers: { stand: {
  baseUrl: `http://127.0.0.1:${server.port}/v1`, api: 'openai-completions', apiKey: 'stand-dummy',
  models: [{ id: 'stand-model', name: 'Stand model', reasoning: false, input: ['text'], contextWindow: 128000, maxTokens: 4096 }],
} } };
await writeFile(path.join(agentDir, 'models.json'), JSON.stringify(models, null, 2));
console.log(`Stand provider listening on ${server.port}`);
for (const signal of ['SIGINT', 'SIGTERM']) process.on(signal, async () => { await server.close(); process.exit(0); });
