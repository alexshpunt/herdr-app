// Which Pi do Settings edit? Copied from `settings-host/src/locate.mjs` in the pierdr repository, where it is tested
// together with the host; keep the two in step. A Pi publishes its own facts (agent dir, folder, trust) as the terminal
// label `pierdr.target` (the pierdr-target Pi extension). A running Pi rewrites its process title and applies
// `--agent-dir` in-process, so the process cannot be read for them.

const labelObject = (labels, name) => {
  const raw = labels?.[name];
  if (typeof raw !== "string") return undefined;
  try { const value = JSON.parse(raw); return value && typeof value === "object" && !Array.isArray(value) ? value : undefined; }
  catch { return undefined; }
};

/** The machine of a terminal address such as "zinpc/t4f"; null for this computer ("t4f"). */
export const machineOf = address => {
  const at = typeof address === "string" ? address.lastIndexOf("/") : -1;
  return at < 0 ? null : address.slice(0, at);
};

export const machineLabel = machine => machine ?? "This computer";

const absolutePath = value => typeof value === "string" && value.length > 1 && !value.includes("\0")
  && (value.startsWith("/") || /^[A-Za-z]:[\\/]/.test(value) || /^\\\\[^\\/]+[\\/][^\\/]+/.test(value));

/**
 * @param {{address?: string, state?: string, pid?: number, foreground?: {pid?: number}, labels?: Record<string, string>}} terminal
 * @returns {{kind: "pi", machine: string | null, terminal?: string, view: "tui"|"gui-v2", pi: {pid: number, mode?: string, version?: string},
 *            target: {agentDir: string, projectRoot?: string, trusted: boolean, piPackage?: string, sessionFile?: string, sessionLeaf?: string, pi: {pid: number}}}
 *          | {kind: "none", reason: string}}
 */
export function locateTarget(terminal) {
  if (!terminal || typeof terminal !== "object") return { kind: "none", reason: "no-terminal" };
  if (terminal.state !== undefined && terminal.state !== "live") return { kind: "none", reason: "terminal-not-live" };
  const label = labelObject(terminal.labels, "pierdr.target");
  if (!label) return { kind: "none", reason: "no-target-label" }; // a shell, another agent, or a Pi without the pierdr-target extension
  if (label.v !== 1 || !Number.isSafeInteger(label.pid) || label.pid < 2 || !absolutePath(label.agentDir) || typeof label.trusted !== "boolean") {
    return { kind: "none", reason: "unsupported-target-label" };
  }
  // A label outlives its Pi if the Pi was killed. It counts only while the terminal still runs that process.
  const known = new Set([terminal.pid, terminal.foreground?.pid, labelObject(terminal.labels, "herdr.pi")?.pid, labelObject(terminal.labels, "herdr.rpc")?.pid]
    .filter(Number.isSafeInteger));
  if (known.size > 0 && !known.has(label.pid)) return { kind: "none", reason: "target-label-stale" };
  const view = terminal.labels?.["herdr.view"] === "gui-v2" || label.mode === "rpc" ? "gui-v2" : "tui";
  return {
    kind: "pi", machine: machineOf(terminal.address), terminal: terminal.address, view,
    pi: { pid: label.pid, ...(typeof label.mode === "string" ? { mode: label.mode } : {}), ...(typeof label.piVersion === "string" ? { version: label.piVersion } : {}) },
    target: { agentDir: label.agentDir, projectRoot: absolutePath(label.cwd) ? label.cwd : undefined, trusted: label.trusted,
      ...(absolutePath(label.piPackage) ? { piPackage: label.piPackage } : {}),
      // Amendment A2: where this Pi's session is, so an adapter can show values that only the session overrides.
      ...(absolutePath(label.sessionFile) ? { sessionFile: label.sessionFile } : {}),
      ...(absolutePath(label.sessionFile) && typeof label.sessionLeaf === "string" && label.sessionLeaf ? { sessionLeaf: label.sessionLeaf } : {}),
      pi: { pid: label.pid } },
  };
}

export const lastSegment = path => String(path ?? "").replace(/[\\/]+$/, "").split(/[\\/]/).pop() || String(path ?? "");

/**
 * What Settings can edit, for the picker: every Pi that reports a target, then each machine's default Pi (the host
 * names its agent dir and the page shows it), alone and with each project folder open on that machine.
 * `terminals`: `terminals()`; `spaces`: `spaces()`; `machines`: `machines()`.
 * Each entry: `{ id, kind: "pi" | "default", machine, title, detail, request }`, where `request` is the `target` of the
 * host's requests and `machine` is what `spawnStream({ on })` takes (null for this computer).
 */
export function candidates({ terminals = [], spaces = [], machines = [] }) {
  const found = [];
  const seen = new Set();
  for (const terminal of terminals) {
    const located = locateTarget(terminal);
    if (located.kind !== "pi") continue;
    const id = `pi:${located.terminal}`;
    if (seen.has(id)) continue;
    seen.add(id);
    found.push({ id, kind: "pi", machine: located.machine, terminal: located.terminal, view: located.view,
      title: `Pi in ${lastSegment(located.target.projectRoot) || "(no folder)"}`,
      detail: [located.machine ?? "this computer", located.view === "gui-v2" ? "GUI v2" : "TUI", located.target.agentDir].join(" · "),
      folder: located.target.projectRoot, request: located.target });
  }
  const names = new Set([null, ...machines.map(machine => machine?.name ?? null)]);
  for (const space of spaces) names.add(space?.machine ?? null);
  for (const machine of names) {
    const where = machine ?? "this computer";
    const key = machine ?? "";
    const id = `default:${key}`;
    found.push({ id, kind: "default", machine, title: `Default Pi on ${where}`, detail: "Global settings of its default agent folder", request: {} });
    const folders = new Set();
    for (const space of spaces) {
      if ((space?.machine ?? null) !== machine || !absolutePath(space?.folder) || folders.has(space.folder)) continue;
      folders.add(space.folder);
      found.push({ id: `default:${key}:${space.folder}`, kind: "default", machine, folder: space.folder,
        title: `Default Pi on ${where}, in ${lastSegment(space.folder)}`, detail: space.folder, request: { projectRoot: space.folder } });
    }
  }
  return found;
}
