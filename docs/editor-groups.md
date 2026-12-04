# Editor groups and downgrade recovery

Each space has its own split tree of editor groups. Switching tabs in one group leaves the other groups alone. A tab still has one stable App tab ID and one stable pane ID; moving it does not restart its terminal or recreate its browser. The sidebar can select a tab by its ID regardless of where it is docked.

## Layout and mod compatibility

The workspace draws one strip per group. The window bar still owns window, sidebar and app controls. A custom strip can opt in with `"tab_group_strip": true` in `mod.json`. Its existing window copy retains its authored props and storage. The App gives each group a separate copy with `props().editor_groups === "strip"`, `props().space` and `props().group`. Use `TabInfo.group` to filter tabs and `TabInfo.selected` for a strip's selection; `TabInfo.active` and global tab indexes keep their window-wide meanings. `window()?.editor_groups` tells the original window bar to omit its old tab row.

`GroupDockRegion` from `herdr-browser` registers a clipped strip viewport or tab with the native gesture. Put it first in its positioned parent, before the tab's own controls. Use `(space, group)` in the viewport, `(space, group, tab)` in each item, and `(space, group, null, true)` for a grip outside the viewport. Close buttons can consume left mouse-down before the drag handler. If the optional component or group props are absent, keep the old host's ordinary strip and handlers. Update the personal `project-tabs` mod before updating the App so the window bar and the group strips don't duplicate tabs during the transition.

## What the upgrade keeps

The original selected split's visible panes become groups in their existing row and column proportions. The focused pane retains the original tab ID. Other panes get deterministic tab IDs and keep their pane IDs and terminal addresses. Inactive split tabs are expanded into the focused group. An originally hidden pane remains hidden. Per-group selection and zoom are private to the window and are not written to the machine's shared layout.

Before replacing a legacy `herdr-app` document, the App creates `herdr-app-before-tab-groups` on that same Core using compare-and-set. Its `value` contains the exact previous layout under `value`, and its old document version under `version`. The App does not replace an existing backup. It also copies `view.json` to `view-before-tab-groups.json` in the App home before writing the new view, when the old view existed.

## Restore the previous version

Restoring the old layout discards placement edits made since the backup. It does not roll back running processes, terminate a terminal, or restore a WebView page that already closed.

1. Close the upgraded App windows using these layouts so they cannot write during recovery. Leave every Core running. Keep a separate copy of the current personal mod files and any layout files being rolled back.
2. For each affected Core, read `herdr-app` and `herdr-app-before-tab-groups` with `doc.get` on that Core. Save the current document and verify that the backup contains the desired pre-upgrade layout.
3. Set `herdr-app` with `doc.set`, using the **current** `herdr-app` version for the compare-and-set and the **backup's nested layout value** as the new value. The version inside the backup describes where it came from; it is not the version to pass to `doc.set`. If compare-and-set fails, stop and inspect the newer document rather than overwriting it.
4. Copy the exact `view-before-tab-groups.json` bytes over `view.json` in the App home. If there was no old view, preserve the current view separately and start the old App without it. Restore the personal files from the rollout receipt if they also need to be rolled back, then reopen the old App against the same running Cores.
