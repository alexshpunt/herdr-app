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
