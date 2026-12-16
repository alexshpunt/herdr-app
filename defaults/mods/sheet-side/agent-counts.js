// Kept in each shipped mod because module imports cannot cross mod roots.
function validPi(terminal) {
  let pi;
  try { pi = JSON.parse(terminal.labels?.["herdr.pi"]); } catch { return false; }
  if (!(pi && pi.version === 1 && Number.isSafeInteger(pi.pid) && pi.pid >= 0
    && typeof pi.session === "string" && pi.session)) return false;
  const exited = terminal.dormant_pi_pid;
  if (Number.isSafeInteger(exited) && (pi.pid === exited || pi.rpcOwner === exited)) return false;
  if (!Number.isSafeInteger(exited) && pi.session === terminal.dormant_pi_session) return false;
  const root = terminal.pid;
  if (terminal.state === "live" && Number.isSafeInteger(root) && pi.pid !== root && pi.pid !== terminal.foreground?.pid) {
    if (pi.rpcOwner !== root || terminal.labels?.["herdr.view"] !== "gui-v2") return false;
    try {
      const route = JSON.parse(terminal.labels["herdr.rpc"] ?? "null");
      if (route?.owner !== root || route.pid !== pi.pid || route.session !== pi.session) return false;
    } catch { return false; }
  }
  return true;
}

// Shell tool sessions may inherit their launching agent's labels.
function shellSession(terminal) {
  let value;
  try { value = JSON.parse(terminal.labels?.["pi.shell"] ?? "null"); } catch { return false; }
  return Boolean(value && value.version === 1 && typeof value.session === "string" && value.session
    && typeof value.agent === "string" && value.agent && ["bash", "powershell", "remote_powershell"].includes(value.tool)
    && typeof value.background === "boolean" && typeof value.started === "string"
    && /^\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d(?:\.\d+)?Z$/.test(value.started)
    && Number.isFinite(Date.parse(value.started)) && typeof value.command === "string" && value.command
    && (value.name === null || typeof value.name === "string"));
}

// A known non-Pi harness takes precedence over an inherited Pi label.
function isPi(terminal, agent) {
  const program = terminal?.program ?? agent?.program;
  if (program?.agent && program.key && !["program", "unknown"].includes(program.key)) return program.key === "pi";
  const app = terminal?.status?.app ?? terminal?.report?.app ?? agent?.app;
  return app ? app === "pi" : validPi(terminal ?? {});
}

export function agentCounts(terminals, agents = []) {
  const counts = { total: 0, yours: 0, helpers: 0, asleep: 0 };
  const listed = new Map(agents.map(agent => [agent.address, agent]));
  const seen = new Set();
  for (const terminal of terminals) {
    if (seen.has(terminal.address)) continue;
    seen.add(terminal.address);
    if (!["live", "asleep", "waking"].includes(terminal.state) || terminal.ended || terminal.status === "ended" || shellSession(terminal)) continue;
    const agent = listed.get(terminal.address);
    if (agent?.ended || agent?.status === "ended") continue;
    if (!validPi(terminal) && !terminal.program?.agent && !agent?.program?.agent && !agent?.app) continue;
    if (terminal.state === "asleep") { counts.asleep++; continue; }
    counts.total++;
    if (isPi(terminal, agent) && (terminal.labels?.["herdr.helper-owner"] || terminal.labels?.["herdr.relation"])) counts.helpers++;
    else counts.yours++;
  }
  for (const agent of agents) {
    if (seen.has(agent.address) || agent.ended || agent.status === "ended" || (!agent.program?.agent && !agent.app)) continue;
    seen.add(agent.address);
    if (agent.state === "finished") continue;
    if (agent.state === "asleep") { counts.asleep++; continue; }
    counts.total++;
    counts.yours++;
  }
  return counts;
}

export function agentCountsDetail(counts) {
  return `${counts.yours} yours · ${counts.helpers} helpers · ${counts.asleep} asleep`;
}
