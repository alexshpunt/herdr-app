// The navigation entries of the Pi extensions pages. No Herdr imports: it runs under `bun test` and in the Settings window.
import { extensionIcon } from "./schema.js";

export const PI_SECTION = "pi";
export const piSection = id => `pi:${id}`;
export const isPiSection = section => section === PI_SECTION || String(section).startsWith("pi:");

/** Entries under the expanded "Pi extensions" heading. */
export function piNavEntries(model) {
  if (model.phase === "ready") {
    // An extension the service could not read has no page: it is listed muted, with the service's own sentence under
    // it, and cannot be opened. It never hides the extensions that work.
    return [
      ...model.extensions.map(extension => ({ id: piSection(extension.id), title: extension.title, icon: extensionIcon(extension.icon) })),
      ...model.problems.map(problem => ({ id: `pi-problem:${problem.package}`, title: problem.package, icon: "package", disabled: true, hint: problem.message })),
    ];
  }
  return [{ id: PI_SECTION, title: "Connecting…", icon: "package" }];
}

/** The navigation groups: one heading over the Pi's extensions, and no heading at all when there is nothing under it
 *  (a Pi whose packages publish no settings). */
export function piNavGroups(model) {
  if (model.phase === "idle" || model.phase === "failed") {
    const status = model.phase === "failed" ? { status: "Unavailable" } : {};
    return [{ entries: [{ id: PI_SECTION, title: "Pi extensions", icon: "package", ...status }] }];
  }
  const entries = piNavEntries(model);
  return entries.length ? [{ heading: "Pi extensions", entries }] : [];
}
