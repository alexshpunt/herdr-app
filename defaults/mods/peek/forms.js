// The list is already in tree order. A missing or unknown snapshot is not an
// empty inbox: project-spaces may not have published it yet.
export function waitingForm(snapshot, terminal, flowId) {
  if (snapshot?.version !== 1 || !Array.isArray(snapshot.forms)) return null;
  const forms = snapshot.forms.filter((form) => form?.kind === "ask" && typeof form.terminal === "string" && typeof form.flowId === "string" && typeof form.title === "string");
  const index = forms.findIndex((form) => form.terminal === terminal && form.flowId === flowId);
  if (index < 0) return null;
  return {
    title: forms[index].title,
    position: index + 1,
    count: forms.length,
    previous: forms[(index + forms.length - 1) % forms.length],
    next: forms[(index + 1) % forms.length],
  };
}
