import { describe, expect, test } from "bun:test";
import { waitingForm } from "./forms.js";

const forms = [
  { kind: "ask", terminal: "pc/one", flowId: "first", title: "First", createdAt: 1 },
  { kind: "ask", terminal: "pc/one", flowId: "second", title: "Second", createdAt: 2 },
  { kind: "ask", terminal: "pc/two", flowId: "third", title: "Third", createdAt: 3 },
];
const snapshot = { version: 1, forms };

describe("waiting forms in tree order", () => {
  test("finds the form by both agent and flow, and wraps across agents", () => {
    expect(waitingForm(snapshot, "pc/one", "first")).toEqual({
      title: "First", position: 1, count: 3, previous: forms[2], next: forms[1],
    });
    expect(waitingForm(snapshot, "pc/two", "third")).toEqual({
      title: "Third", position: 3, count: 3, previous: forms[1], next: forms[0],
    });
    expect(waitingForm(snapshot, "pc/one", "third")).toBeNull();
  });

  test("a single question wraps to itself", () => {
    expect(waitingForm({ version: 1, forms: [forms[0]] }, "pc/one", "first")).toEqual({
      title: "First", position: 1, count: 1, previous: forms[0], next: forms[0],
    });
  });

  test("does not offer navigation for an unloaded, unsupported or missing form", () => {
    for (const data of [undefined, null, {}, { version: 2, forms }, { version: 1, forms: [] }, { version: 1, forms: null }]) {
      expect(waitingForm(data, "pc/one", "first")).toBeNull();
    }
  });
});
