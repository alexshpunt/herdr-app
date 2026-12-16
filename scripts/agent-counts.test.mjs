import { describe, expect, test } from "bun:test";
import { readFileSync } from "node:fs";
import { agentCounts as sheetCounts } from "../defaults/mods/sheet-side/agent-counts.js";
import { agentCounts as statusCounts } from "../defaults/mods/workspace-status/agent-counts.js";
import { agentCounts as aboutCounts } from "../defaults/mods/win98/agent-counts.js";

const pi = (pid = 1, session = "session") => JSON.stringify({ version: 1, pid, session });
const terminal = (address, state, labels = {}, program = null) => ({ address, state, labels, program });

// Mod roots are isolated at runtime; fail CI if their copies ever drift.
test("isolated mod counting implementations are identical", () => {
  const source = mod => readFileSync(new URL(`../defaults/mods/${mod}/agent-counts.js`, import.meta.url), "utf8");
  expect(source("sheet-side")).toBe(source("workspace-status"));
  expect(source("sheet-side")).toBe(source("win98"));
});

for (const [name, count] of [["sidebar", sheetCounts], ["status bar", statusCounts], ["About", aboutCounts]]) {
  describe(name, () => {
    test("counts live agents and helpers once, with asleep separate", () => {
      const records = [
        terminal("a", "live", { "herdr.pi": pi() }),
        terminal("b", "live", { "herdr.pi": pi(2), "herdr.helper-owner": "owner" }),
        terminal("c", "waking", { "herdr.pi": pi(3), "herdr.relation": "subagent" }),
        terminal("d", "asleep", { "herdr.pi": pi(4) }),
        terminal("e", "asleep", { "herdr.pi": pi(5), "herdr.relation": "replica" }),
        terminal("f", "live"),
        terminal("g", "finished", { "herdr.pi": pi(6) }),
        terminal("h", "live", {}, { agent: true, key: "codex" }),
        terminal("i", "live", { "herdr.pi": pi(9), "herdr.relation": "replica" }, { agent: true, key: "claude-code" }),
        terminal("j", "live", {}, { agent: true, key: "pi" }),
      ];
      const paneAgents = [{ address: "a", app: "pi" }, { address: "k", app: "pi" }, { address: "f", program: { key: "bash", agent: false } }];
      expect(count(records, paneAgents)).toEqual({ total: 7, yours: 5, helpers: 2, asleep: 2 });
    });

    test("excludes shell tool sessions, ended records and duplicate addresses", () => {
      const shell = JSON.stringify({ version: 1, session: "s", agent: "a", tool: "bash", background: false, started: "2026-01-01T00:00:00Z", command: "ls", name: null });
      const records = [terminal("shell", "live", { "herdr.pi": pi(), "pi.shell": shell }), terminal("live", "live", { "herdr.pi": pi() }), terminal("live", "live", { "herdr.pi": pi() }), terminal("ended", "finished", { "herdr.pi": pi() })];
      const agents = [{ address: "shell", app: "pi" }, { address: "ended", app: "pi" }, { address: "gone", app: "pi", state: "finished" }, { address: "sleep", app: "pi", state: "asleep" }];
      expect(count(records, agents)).toEqual({ total: 1, yours: 1, helpers: 0, asleep: 1 });
    });

    test("does not count a shell retaining an exited foreground Pi label", () => {
      const stale = { ...terminal("shell", "live", { "herdr.pi": pi(42) }), pid: 10, foreground: { pid: 10 } };
      const dormant = { ...terminal("dormant", "live", { "herdr.pi": pi(43) }), dormant_pi_pid: 43 };
      expect(count([stale, dormant], [])).toEqual({ total: 0, yours: 0, helpers: 0, asleep: 0 });
    });

    test("ignores malformed and incomplete Pi identities without an agent program", () => {
      const invalid = ["not json", "null", "{}", JSON.stringify({ version: 2, pid: 1, session: "s" }), pi(-1), pi(1.5), pi("1"), pi(1, ""), pi(1, null)];
      expect(count(invalid.map((value, i) => terminal(String(i), "live", { "herdr.pi": value })), [])).toEqual({ total: 0, yours: 0, helpers: 0, asleep: 0 });
    });
  });
}
