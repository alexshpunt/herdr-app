// Invoked directly by verified target Node. The prompt is read only from stdin.
const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');

try {
  const id = require('node:crypto').randomUUID().replaceAll('-', '');
  const bytes = fs.readFileSync(0);
  if (!bytes.length) throw new Error('Empty snapshot');
  // Match the installer and Pi's agent directory, including isolated profiles.
  const home = os.homedir();
  const configured = process.env.PI_CODING_AGENT_DIR;
  const agent = configured ? path.resolve(configured === '~' ? home
    : /^~[\\/]/.test(configured) ? path.join(home, configured.slice(2)) : configured)
    : path.join(home, '.pi', 'agent');
  const directory = path.join(agent, 'herdr-workflow-prompts');
  try { fs.mkdirSync(directory, { mode: 0o700 }); }
  catch (error) { if (error.code !== 'EEXIST') throw error; }
  const stat = fs.lstatSync(directory);
  if (!stat.isDirectory() || (process.platform !== 'win32' && (stat.uid !== process.getuid() || (stat.mode & 0o077)))) {
    throw new Error('Snapshot directory is not private');
  }
  const file = path.join(directory, id);
  const fd = fs.openSync(file, 'wx', 0o600);
  try {
    try { fs.writeFileSync(fd, bytes); fs.fsyncSync(fd); }
    finally { fs.closeSync(fd); }
  } catch (error) {
    fs.rmSync(file, { force: true });
    throw error;
  }
  process.stdout.write(id);
} catch {
  // Do not put bytes (or provider-facing instructions) into process output.
  process.exitCode = 1;
}
