// The list is already in tree order. A missing or unknown snapshot is not an
// empty inbox: project-spaces may not have published it yet.
function validEntry(entry) {
  if (typeof entry?.terminal !== "string" || typeof entry.title !== "string") return false;
  if (entry.kind === "ask") return typeof entry.flowId === "string";
  if (entry.kind === "review") return typeof entry.id === "string" && typeof entry.mod === "string" && entry.props !== null && typeof entry.props === "object" && !Array.isArray(entry.props);
  return false;
}

export function waitingEntry(snapshot, terminal, kind, id) {
  if (snapshot?.version !== 1 || !Array.isArray(snapshot.forms)) return null;
  const forms = snapshot.forms.filter(validEntry);
  const index = forms.findIndex((form) => form.kind === kind && form.terminal === terminal && (kind === "ask" ? form.flowId : form.id) === id);
  if (index < 0) return null;
  return {
    title: forms[index].title,
    position: index + 1,
    count: forms.length,
    previous: forms[(index + forms.length - 1) % forms.length],
    next: forms[(index + 1) % forms.length],
  };
}

export function waitingForm(snapshot, terminal, flowId) {
  return waitingEntry(snapshot, terminal, "ask", flowId);
}

export function peekTarget(entry) {
  if (entry.kind === "ask") return { command: "terminal.peek", args: { terminal: entry.terminal, view: "ask", flowId: entry.flowId } };
  return { command: "mod.peek", args: { mod: entry.mod, terminal: entry.terminal, props: entry.props, name: entry.name, entry: entry.id } };
}
