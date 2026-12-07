import { test, expect } from "bun:test";
import { HostClient } from "../defaults/frame/settings/pi-host.js";
import {
  ACCOUNT_SECTION, accountSection, isAccountSection, pageOfSection, resolvePage, missingOperations, offeredPages, frameState,
} from "../defaults/frame/settings/account-model.js";

test("section names: the bare section and one page each", () => {
  expect(ACCOUNT_SECTION).toBe("account");
  expect(accountSection("models")).toBe("account:models");
  expect(isAccountSection("account")).toBe(true);
  expect(isAccountSection("account:keys")).toBe(true);
  expect(isAccountSection("accounting")).toBe(false);
  expect(isAccountSection("pi:stereo")).toBe(false);
  expect(isAccountSection(undefined)).toBe(false);
  expect(pageOfSection("account:keys")).toBe("keys");
  expect(pageOfSection("account")).toBeNull();
});

test("the bare section returns to the page shown last, else the first; a named page that is not offered falls back", () => {
  const ids = ["models", "keys"];
  expect(resolvePage(ids, "account")).toBe("models");
  expect(resolvePage(ids, "account", "keys")).toBe("keys");
  expect(resolvePage(ids, "account", "gone")).toBe("models");
  expect(resolvePage(ids, "account:keys", "models")).toBe("keys");
  expect(resolvePage(ids, "account:gone")).toBe("models");
  expect(resolvePage([], "account")).toBeNull();
});

test("a page is offered only when the service lists every operation it calls", () => {
  const pages = [
    { id: "models", title: "Model providers", requires: ["account.providers.list", "account.login.start"] },
    { id: "keys", title: "Extension keys", requires: ["account.extensions.list"] },
    { id: "plain", title: "Plain" },
  ];
  const hello = { ops: ["hello", "account.providers.list", "account.login.start", "account.extensions.list"] };
  const ids = (list: { id: string }[]) => list.map(page => page.id);
  expect(ids(offeredPages(pages, hello))).toEqual(["models", "keys", "plain"]);
  const old = { ops: ["hello", "account.providers.list"] };
  expect(missingOperations(pages[0], old)).toEqual(["account.login.start"]);
  expect(ids(offeredPages(pages, old))).toEqual(["plain"]);
  expect(ids(offeredPages(pages, undefined))).toEqual(["plain"]);
});

test("the frame state follows the Pi chosen and its service", () => {
  const client = { exited: null, hello: { ops: [] } };
  expect(frameState({ choice: null, phase: "idle" })).toBe("no-target");
  expect(frameState({ choice: {}, phase: "connecting" })).toBe("connecting");
  expect(frameState({ choice: {}, phase: "failed" })).toBe("failed");
  expect(frameState({ choice: {}, phase: "ready", client })).toBe("ready");
  expect(frameState({ choice: {}, phase: "ready", client: { ...client, exited: { code: 1 } } })).toBe("stopped");
  expect(frameState({ choice: {}, phase: "ready", client: null })).toBe("stopped");
});

test("a request may outlive the default limit when it waits on purpose; others time out as before", async () => {
  const written: string[] = [];
  const stream = { onLine() { return () => {}; }, onExit() { return () => {}; }, write(line: string) { written.push(line); }, kill() {} };
  const client = new HostClient(() => stream);
  client.stream = stream;
  const short = client.call("settings.read", {});
  const long = client.call("account.login.events", {}, { timeoutMs: 45000 });
  const settled: string[] = [];
  short.catch((error: { code: string }) => settled.push(`short:${error.code}`));
  long.catch((error: { code: string }) => settled.push(`long:${error.code}`));
  client.sweep(Date.now() + 21000);
  await Promise.resolve();
  await Promise.resolve();
  expect(settled).toEqual(["short:TIMEOUT"]);
  expect(client.busy).toBe(true);
  client.sweep(Date.now() + 46000);
  await Promise.resolve();
  await Promise.resolve();
  expect(settled).toEqual(["short:TIMEOUT", "long:TIMEOUT"]);
  expect(written.length).toBe(2);
});
// Model providers -------------------------------------------------------------------------------------------------

import { statusView, visibleProviders, deriveView, monogram, methodSummary, errorText, ProviderModel } from "../defaults/frame/settings/account-provider-model.js";
import { logoFor, LOGO_IDS } from "../defaults/frame/settings/account-logos.js";
import { existsSync } from "node:fs";

const provider = (id: string, extra: Record<string, unknown> = {}) => ({
  id, name: id.toUpperCase(), origin: "pi", methods: [{ type: "api_key", name: "API key", canLogin: true }],
  status: { configured: false, source: "none", verification: "unverified" }, canLogout: false, loginInProgress: false, ...extra,
});

test("a status says where the credential comes from, and a key Pi cannot check is unverified, never valid", () => {
  expect(statusView(provider("a")).kind).toBe("none");
  const key = statusView(provider("a", { status: { configured: true, source: "stored", storedType: "api_key" } }));
  expect([key.kind, key.label, key.unverified, key.good]).toEqual(["stored-key", "Key saved", true, true]);
  expect(key.note).toContain("unverified");
  const signin = statusView(provider("a", { status: { configured: true, source: "stored", storedType: "oauth", verification: "provider-issued" } }));
  expect([signin.kind, signin.label, signin.unverified]).toEqual(["stored-signin", "Connected", false]);
  const env = statusView(provider("a", { status: { configured: true, source: "environment", label: "FOO_KEY" } }));
  expect([env.kind, env.label, env.good]).toEqual(["outside", "From FOO_KEY", false]);
  for (const source of ["runtime", "fallback", "models_json_key", "models_json_command"]) {
    expect(statusView(provider("a", { status: { configured: true, source } })).kind).toBe("outside");
  }
});

test("the list groups common providers first, sorts by name, and search and filter narrow it", () => {
  const list = [provider("zeta"), provider("openai"), provider("alpha", { status: { configured: true, source: "stored", storedType: "api_key" } }), provider("anthropic")];
  const all = visibleProviders(list);
  expect(all.groups.map(group => group.title)).toEqual(["Common providers", "All other providers"]);
  expect(all.groups[0].providers.map(p => p.id)).toEqual(["anthropic", "openai"]); // the mockup's order of common providers
  expect(all.groups[1].providers.map(p => p.id)).toEqual(["alpha", "zeta"]);
  expect(visibleProviders(list, { filter: "connected" }).groups[0].providers.map(p => p.id)).toEqual(["alpha"]);
  expect(visibleProviders(list, { filter: "available" }).total).toBe(3);
  expect(visibleProviders(list, { search: " ZET " }).groups[0].providers.map(p => p.id)).toEqual(["zeta"]);
  expect(visibleProviders(list, { search: "nothing" }).groups).toEqual([]);
  expect(visibleProviders([provider("zeta")]).groups.map(group => group.title)).toEqual(["Model providers"]);
});

test("events become what the sheet shows: the link, the device code, and only the questions still open", () => {
  const events = [
    { seq: 1, kind: "prompt", requestId: "q1", promptType: "select", message: "How?", options: [{ id: "browser", label: "Browser" }] },
    { seq: 2, kind: "prompt_closed", requestId: "q1", reason: "answered" },
    { seq: 3, kind: "auth_url", url: "https://example.test/auth", instructions: "Sign in." },
    { seq: 4, kind: "prompt", requestId: "q2", promptType: "manual_code", message: "Code" },
    { seq: 5, kind: "device_code", userCode: "AB-12", verificationUri: "https://example.test/device", expiresAt: "2030-01-01T00:00:00Z" },
    { seq: 6, kind: "progress", message: "Waiting…" },
  ];
  const view = deriveView(events, [{ requestId: "q2", promptType: "manual_code" }]);
  expect(view.authUrl).toEqual({ url: "https://example.test/auth", instructions: "Sign in." });
  expect(view.device.userCode).toBe("AB-12");
  expect(view.prompts.map(prompt => prompt.requestId)).toEqual(["q2"]);
  expect(view.progress).toBe("Waiting…");
  expect(deriveView(events, []).prompts).toEqual([]); // an answered question leaves at once, before the host confirms
});

test("monograms, summaries and logos: a logo only where a file exists, otherwise two initials", () => {
  expect(monogram({ id: "openai-codex", name: "OpenAI Codex" })).toBe("CX");
  expect(monogram({ id: "x", name: "Fake Key" })).toBe("FK");
  expect(monogram({ id: "x", name: "Single" })).toBe("S");
  expect(methodSummary(provider("a", { methods: [{ type: "oauth", name: "Claude", canLogin: true }, { type: "api_key", name: "Key", canLogin: true }] }))).toBe("Sign-in or API key");
  expect(methodSummary(provider("a", { origin: "extension" }))).toBe("API key · from an extension");
  expect(logoFor("openai")).toBeNull();
  expect(logoFor("anthropic")).toBe("logos/anthropic");
  expect(logoFor("constructor")).toBeNull();
  for (const id of LOGO_IDS) expect(existsSync(`defaults/frame/settings/${logoFor(id)}.svg`)).toBe(true);
});

test("errors are plain words, and a failed list keeps the old one", async () => {
  expect(errorText({ code: "LOGIN_IN_PROGRESS" })).toContain("already running");
  expect(errorText({ code: "PI_SDK_UNAVAILABLE" })).toContain("Pi was not found");
  expect(errorText({ code: "X", message: "raw" })).toBe("raw");
  let fail = false;
  const client = { call: async () => { if (fail) throw Object.assign(new Error("down"), { code: "HOST_UNAVAILABLE" }); return { providers: [provider("a")], warnings: [], pi: { version: "1.8.0" } }; } };
  const model = new ProviderModel({ host: () => ({ client, target: {} }), changed: () => {} });
  await model.load();
  expect(model.status).toBe("ready");
  fail = true;
  await model.load({ refresh: true });
  expect(model.status).toBe("ready");
  expect(model.providers.length).toBe(1);
  expect(model.currentNotice()).toContain("Could not refresh the list");
});
