// The sheets of `connections` credentials (Linear's named connections) in Settings → Account → Extension keys. The list
// draws one row for such a credential and its Manage button opens the extension's sheet; this file says who owns it.
//
// An extension with its own connections sheet adds one line to CONNECTION_SHEETS: its extension id and a factory
// `(account, page) => component`. The component has (all but the first four optional):
//   open(kx, openerId)   Manage or Connect was pressed: show the sheet; hand the keyboard back to `openerId` when it closes
//   sheetOpen            true while the sheet shows
//   overlay(t, cx)       the sheet's element, or null
//   closeSheet(kx)       Escape: step back one level, close at the top
//   show(cx)             the page became visible or the host is a new one
//   hostChanged()        forget everything about the old host
//   keyDown(e, kx)       a key it handles: return true
//   tick(cx)             every 300 ms
//   close()              Settings closes
// An extension with no entry gets `ConnectionsList`: the connections it has, read-only.
import { div } from "gpui-kit";
import { v_flex, h_flex } from "gpui-base";
import { typography, uiText, uiSize } from "herdr";
import { AccountSheet } from "./account-sheet.js";
import { LinearConnections } from "./linear.js";

// One extension per line, so a sheet that lands next to this one only adds a line.
export const CONNECTION_SHEETS = {
  "pi-agent-linear": account => new LinearConnections(account),
};

const STATES = { connected: "Connected", expired: "Sign-in expired", error: "Needs attention", "signed-out": "Signed out" };

/** "Ada · acme" for a connection's identity, or null. */
export function identityText(connection) {
  const identity = connection.identity;
  if (!identity) return null;
  const workspace = identity.workspace?.name ?? identity.workspace?.slug;
  return [identity.name ?? identity.email, workspace].filter(Boolean).join(" · ") || null;
}

/** What an extension without its own sheet shows: its connections, read-only. */
export class ConnectionsList {
  /** @param account the Account frame @param page the Extension keys page @param {string} key the row's key */
  constructor(account, page, key) {
    this.account = account;
    this.page = page;
    this.key = key;
    this.sheet = new AccountSheet(account.controls);
    this.sheetOpen = false;
    this.opener = null;
  }

  open(kx, openerId) {
    this.opener = openerId;
    this.sheetOpen = true;
    this.account.controls.restore("connections-sheet-done", kx); // the keyboard goes into the sheet
    kx.notify();
  }

  closeSheet(kx) {
    this.sheetOpen = false;
    if (this.opener) this.account.controls.restore(this.opener, kx);
    this.opener = null;
    kx.notify();
  }

  hostChanged() { this.sheetOpen = false; this.opener = null; }

  overlay(t) {
    const row = this.sheetOpen && this.page.model.row(this.key);
    if (!row) return null;
    const id = "connections-sheet";
    const list = row.credential.connections ?? [];
    const lines = list.map(connection => v_flex().w_full().gap(uiSize(2))
      .child(h_flex().w_full().gap(uiSize(8)).justify_between().text_size(uiText.body)
        .child(div().min_w(0).truncate().font_weight(typography("weights").label).text_color(t.foreground).child(connection.name))
        .child(div().flex_none().whitespace_nowrap().text_size(uiText.secondary).text_color(connection.state === "connected" ? t.ansi2 : t.blocked).child(STATES[connection.state] ?? connection.state)))
      .when(Boolean(identityText(connection)), el => el.child(div().text_size(uiText.secondary).text_color(t.muted).truncate().child(identityText(connection)))));
    const body = list.length ? lines : [div().text_size(uiText.body).text_color(t.muted).child(`${row.credential.label} has no connection yet.`)];
    return this.sheet.render(t, {
      id, title: row.credential.label, icon: "key", onClose: kx => this.closeSheet(kx), body,
      actions: [this.account.controls.button(t, `${id}-done`, "Done", (_e, kx) => this.closeSheet(kx), { primary: true, behind: false })],
    });
  }
}
