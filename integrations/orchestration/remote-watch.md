# Remote wait document protocol

A Pi waiting on terminals that its own Core cannot see registers them with the App. The App sees those terminals through its own Core's event stream and sends wakeups to a document on the Pi's Core. A wakeup is a hint to read the current agent state, not the state itself. The registration covers arbitrary target lists, including tamed or transferred helpers.

Each parent terminal has a document named `rw.<terminal-id>` on its Core. The terminal ID is the bare Core ID, not its display name or App-qualified address. Its value has this shape:

```json
{
  "version": 1,
  "terminal": "t123",
  "watches": {
    "unique-wait-nonce": ["peer/t456", "other/t789"]
  },
  "event": "app:42"
}
```

Each watch has a unique nonce and an array of the target addresses as known to the App. Several waits in one parent can share a document. The Pi changes only its own entry in `watches` with `doc.get` and compare-and-set `doc.set`, preserving other entries and `event`. It removes that entry when the wait ends. The App changes only `event` with compare-and-set, preserving registrations. `event` is an opaque token: compare it for change, never interpret its value or treat it as a status.

Subscribe to the document before writing a registration. Keep the token observed in the successful registration write, then wait for a different token as the App's acknowledgement. After that acknowledgement, and after each subsequent change, read the current agent states. A change can coalesce several terminal events. Capture the subscription cursor before the read and check it again before sleeping so a concurrent event cannot be lost. On `missed` or a broken subscription, reconnect, subscribe again and read both the document and current states. A missing acknowledgement does not mean that no target changed.

The App acknowledges a new registration, signals when a watched terminal's state changes or disappears, and signals again after an event-stream resynchronization. It reconstructs registrations from documents after startup or reconnection. A temporary machine disconnect is not proof that its parent terminal has gone; the App cleans up the document when the parent's terminal is definitively removed. The Pi retains the existing fallback for helpers without a program status. An unavailable App or document subscription must not silently restore periodic remote polling.

If document discovery, registration reads, or wakeup writes fail, the App retries once immediately and retains pending work for the next Core event. This does not guarantee delivery while the stream remains silent. On the existing idle reminder, the parent re-reads the targets' current state as a final recovery path; it does not add a polling timer.
