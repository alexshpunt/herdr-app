import { describe, expect, test } from "bun:test";
import { waitingEntry, waitingForm, peekTarget } from "./forms.js";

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

describe("questions and reviews in tree order", () => {
  const ask = forms[0];
  const review = { kind: "review", terminal: "pc/two", id: "review-1", title: "Review title", mod: "project-plannotator", props: { url: "http://example.test" }, name: "Review" };
  const mixed = { version: 1, forms: [ask, review] };

  test("moves from an ask to a review and back, retaining each target", () => {
    const fromAsk = waitingForm(mixed, ask.terminal, ask.flowId);
    expect(fromAsk.position).toBe(1);
    expect(fromAsk.count).toBe(2);
    expect(peekTarget(fromAsk.next)).toEqual({ command: "mod.peek", args: { terminal: review.terminal, mod: review.mod, props: review.props, name: review.name, entry: review.id } });
    const fromReview = waitingEntry(mixed, review.terminal, "review", review.id);
    expect(fromReview).toEqual({ title: review.title, position: 2, count: 2, previous: ask, next: ask });
    expect(peekTarget(fromReview.next)).toEqual({ command: "terminal.peek", args: { terminal: ask.terminal, view: "ask", flowId: ask.flowId } });
  });

  test("does not offer navigation for unknown review or malformed entries", () => {
    expect(waitingEntry(mixed, "pc/one", "review", review.id)).toBeNull();
    expect(waitingEntry(mixed, review.terminal, "review", "missing")).toBeNull();
    const invalid = { ...review, mod: null };
    expect(waitingForm({ version: 1, forms: [ask, invalid] }, ask.terminal, ask.flowId).count).toBe(1);
  });
});
