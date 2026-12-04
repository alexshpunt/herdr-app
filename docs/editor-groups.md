# Editor groups and downgrade recovery

Each space has its own split tree of editor groups. Switching tabs in one group leaves the other groups alone. A tab still has one stable App tab ID and one stable pane ID; moving it does not restart its terminal or recreate its browser. The sidebar can select a tab by its ID regardless of where it is docked.

## Layout and mod compatibility

The workspace draws one strip per group. The window bar still owns window, sidebar and app controls. A custom strip can opt in with `"tab_group_strip": true` in `mod.json`. Its existing window copy retains its authored props and storage. The App gives each group a separate copy with `props().editor_groups === "strip"`, `props().space` and `props().group`. Use `TabInfo.group` to filter tabs and `TabInfo.selected` for a strip's selection; `TabInfo.active` and global tab indexes keep their window-wide meanings. `window()?.editor_groups` tells the original window bar to omit its old tab row.

`GroupDockRegion` from `herdr-browser` registers a clipped strip viewport or tab with the native gesture. Put it first in its positioned parent, before the tab's own controls. Use `(space, group, null, null, selectedLabel)` in the viewport, `(space, group, tab, null, label)` in each item, and `(space, group, null, true, selectedLabel)` for a grip outside the viewport. Pass the same label you display on the tab, so the ghost can identify it. Close buttons can consume left mouse-down before the drag handler. If the optional component or group props are absent, keep the old host's ordinary strip and handlers. Update the personal `project-tabs` mod before updating the App so the window bar and the group strips don't duplicate tabs during the transition.

## What the upgrade keeps

The original selected split's visible panes become groups in their existing row and column proportions. The focused pane retains the original tab ID. Other panes get deterministic tab IDs and keep their pane IDs and terminal addresses. Inactive split tabs are expanded into the focused group. An originally hidden pane remains hidden. Per-group selection and zoom are private to the window and are not written to the machine's shared layout.

Before replacing a legacy `herdr-app` document at version `N`, the App creates `herdr-app-b-N` on the same Core using compare-and-set. The backup's `value` is the exact previous layout. The App never overwrites a backup; if another App writes a newer legacy version, the retry snapshots that version separately. The App also saves the first existing `view.json` as `view-before-tab-groups.json` before overwriting it.

## Restore the previous version

Restoring the old layout discards placement edits made since the backup. It does not roll back running processes, terminate a terminal, or restore a WebView page that already closed.

Before upgrading, put each Core's current `herdr-app` version in the rollout receipt. Copy the exact existing `view.json`, personal mod and layout files (or record their absence), even if the App has made a backup on a previous upgrade.

1. Close the upgraded App windows using these layouts so they cannot write during recovery. Leave every Core running. Keep a separate copy of the current personal mod and layout files.
2. On each affected Core, read `herdr-app` and the corresponding `herdr-app-b-N` with `doc.get`. Use the version in the receipt, or the backup name from the App's successful “migrated layout to editor groups” log entry if the old App saved again during rollout. Save the current document and verify that the backup contains the desired pre-upgrade layout.
3. Set `herdr-app` with `doc.set`, using the **current** `herdr-app` version for the compare-and-set and the **backup's value** as the new value. The version in the backup's name identifies the old layout; it is not the compare-and-set version. If the compare-and-set fails, stop and inspect the newer document rather than overwriting it.
4. Restore the exact previous `view.json` from the receipt, or use `view-before-tab-groups.json` if recovering the first upgrade. If there was no old view, keep the current view separately and start the old App without it. Restore the personal files from the same receipt, then reopen the old App against the same running Cores.
