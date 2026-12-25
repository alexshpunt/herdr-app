//! Every command the app runs, defined once. Keys, menus, mods and
//! `herdr-app do` all run these; key checks, `herdr-app commands` and the docs come
//! from this list. Mods' own commands are `<mod>.<command>`.

use serde_json::{json, Value};

/// Older Pi integrations retain their existing shorter attempt budget.
pub(crate) const LEGACY_PANE_VIEW_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(44);

pub struct Arg {
    pub name: &'static str,
    pub required: bool,
}

pub struct Command {
    pub name: &'static str,
    pub args: &'static [Arg],
    pub about: &'static str,
}

const fn req(name: &'static str) -> Arg {
    Arg {
        name,
        required: true,
    }
}

const fn opt(name: &'static str) -> Arg {
    Arg {
        name,
        required: false,
    }
}

const fn cmd(name: &'static str, args: &'static [Arg], about: &'static str) -> Command {
    Command { name, args, about }
}

pub const COMMANDS: &[Command] = &[
    // What exists.
    cmd("space.new", &[opt("name"), opt("folder"), opt("tab"), opt("argv"), opt("task"), opt("machine"), opt("focus"), opt("profile")],
        "Make a space: its name (default: none, so it's called after where its first terminal is), the folder its terminals start in (default: the focused terminal's; empty string: the home folder of the machine the space lives on, this computer's or another machine's), its first tab's name (default: none, so it's called by its number), optionally an agent (argv) and its first message (task), and the machine it lives on (`hc machine ls`; default the focused space's machine for keys and clicks, this computer for scripts; empty string: this computer; its terminals start in that machine's home unless folder). Give profile with argv [\"pi\"] for one launch using the saved role, without fallback. It is shown at once; focus false keeps the shown space and tab (with no space shown, the new space is shown)."),
    cmd("space.close", &[opt("id"), opt("confirmed")], "Close a space and end its terminals (asks first unless confirmed)."),
    cmd("space.rename", &[opt("id"), opt("name")], "Rename a space (asks the person when no name; an empty name: called after where its first terminal is again)."),
    cmd("space.move", &[req("id"), req("index")], "Move a space to a position (1 = first)."),
    cmd("tab.new", &[opt("name"), opt("space"), opt("group"), opt("folder"), opt("argv"), opt("task"), opt("mod"), opt("props"), opt("focus")],
        "Make a tab in a space (default: the selected one) and optional editor group (default: the selected or owning agent's group; name default: none, so it's called by its number) with a terminal in folder (default: the focused terminal's; empty string: the space's machine's home), optionally an agent (argv) and its first message (task); or with a mod as its only pane (`mod`, its `props`: a file, a board). It is shown at once; focus false adds it last in its space (a tab opened for an agent: after that agent's tabs) and keeps the shown space and the target space's selected tab. With no space open, a person's new tab starts a space (as space.new)."),
    cmd("tab.close", &[opt("id"), opt("confirmed")], "Close a tab and end its terminals."),
    cmd("tab.rename", &[opt("id"), opt("name")], "Rename a tab (asks the person when no name; an empty name: called by its number again)."),
    cmd("tab.move", &[opt("id"), opt("index"), opt("by")], "Move a tab (the active one if no id) to a position in its space (1 = first), or `by` places left (-) or right (+), wrapping."),
    cmd("pane.split", &[req("direction"), opt("pane"), opt("argv"), opt("folder"), opt("mod"), opt("props")], "Split a pane (default: the focused one) \"right\" or \"down\" with a new terminal in folder (default: the pane's terminal's folder; empty string: the pane's machine's home), or with a mod (`mod`, its `props`) beside it."),
    cmd("pane.close", &[opt("pane")], "Close a pane and end its terminal."),
    cmd("app.open", &[req("mod"), opt("app"), opt("props"), opt("title"), opt("for"), opt("space"), opt("reuse"), opt("focus")],
        "Open a mod as an app in a tab of its own (title: its name; default: the app's label) and show it. focus false opens or updates it in the background without changing the selection or keyboard focus. It is opened for the agent the pane of `for` works for (a terminal: an address, or the id on its machine with space naming its space there; default: the focused pane): that agent's own terminal, else the agent the pane's tab was opened for, else the agent focused last in that tab. Its tab goes after the agent's tab and its earlier tabs and closes with the agent; without an agent it goes after the selected tab. app: which of the mod's mod.json `app` registrations it is. props get `app` (the registration), `origin` (the agent) and `project` (the agent's Git work tree or folder) unless given. An open app is shown again instead, its running copy given the props from nextLink(): with reuse \"agent\" (the default, or the registration's `reuse`) the one opened for that agent, \"project\" the one for that agent on the same project, \"none\" never, and no later open shows one opened so (its props get `reuse: \"none\"`). Returns space, tab, pane and reused."),
    cmd("app.beside", &[opt("tab")], "Move an app's tab (default: the selected one) into an editor group to the right of its agent's group. The app keeps running."),
    cmd("app.apart", &[opt("pane")], "Move an app beside its agent (default: the focused pane) back into the agent's group after the agent's tab. The app keeps running."),
    cmd("terminal.open", &[opt("argv"), opt("folder"), opt("place"), opt("name")], "Start a terminal: as a new tab (place \"tab\", default), or \"right\"/\"down\" of the focused pane."),
    cmd("terminal.keep", &[req("terminal"), opt("place")], "Give a running terminal without a pane (a sub-agent) a pane: a new tab, or \"right\"/\"down\"."),
    cmd("terminal.park", &[req("terminal")], "Take a terminal's pane away and disable core keep; it keeps running (a sub-agent shows under its parent again)."),
    cmd("terminal.right_click", &[req("to"), opt("terminal")], "Where right-clicks in a terminal (default: the focused one) go when its program takes the mouse: \"program\" or \"menu\" (Herdr's, the default). Shift+right-click is always the menu."),
    cmd("terminal.pin", &[req("terminal"), req("pinned")], "Pin an agent to the top of the agent lists (pinned true) or unpin it (false). Pins are kept with the terminal, so every Herdr client shows them, and end with it."),
    cmd("terminal.kill", &[req("terminal")], "End a terminal and its sub-agents. Spare branches whose first sub-agent has a pane or a herdr.space label. Core still applies parent-lifetime rules."),
    cmd("terminal.restart", &[req("terminal"), opt("confirmed")], "Restart a recoverable terminal in place with its saved session. Pass confirmed: true to restart a working agent or an agent with live helpers."),
    // What you see.
    cmd("space.select", &[opt("index"), opt("id")], "Show a space (by position or id)."),
    cmd("space.next", &[], "Show the next space."),
    cmd("space.prev", &[], "Show the previous space."),
    cmd("tab.select", &[opt("index"), opt("id")], "Show a tab (by position in the space, or id)."),
    cmd("tab.settle", &[opt("id")], "Put a tab away on this screen (default: the shown one): out of the lists, still running. It comes back when shown or when an agent in it needs you."),
    cmd("tab.unsettle", &[opt("id")], "Bring a settled tab back to the lists."),
    cmd("tab.next", &[], "Show the next tab."),
    cmd("tab.prev", &[], "Show the previous tab."),
    cmd("pane.zoom", &[opt("pane")], "Show only this pane of its tab, or all again."),
    cmd("pane.rename", &[opt("pane"), opt("name")], "Name a pane (default: the focused one; asks the person when no name; an empty name: unnamed again)."),
    cmd("pane.focus", &[opt("pane"), opt("terminal")], "Focus a pane (or the pane showing a terminal)."),
    cmd("pane.view", &[req("view"), opt("pane"), opt("terminal"), opt("recover")], "Show a tab pane's view: `\"gui\"`, `\"tui\"`, `\"gui-v2\"` or `\"toggle\"`. Target a tab pane or its terminal; default: the focused tab pane. Sidebar helper peeks are not switch targets. An explicit peek target, or an implicit request when a peek has the keyboard, returns `refused` with code `unsupported-peek`. It does not switch the tab behind the peek. Open the helper as a tab to switch or recover it.\n\nGUI v2 switches an eligible idle Pi in place and leaves other panes and the default unchanged. Show a GUI v2 pane before returning it to TUI.\n\nFor a normal switch into or out of GUI v2, the CLI waits for a final result with `attemptId` and `view`. `committed` (exit 0) means the destination was verified on the same Pi session; for GUI v2, Stereo View also confirmed that it mounted and connected. `refused` (exit 1) includes a stable `code` and a human-readable `reason`. `failed` (exit 1) means Pi or the switch reported a failure. `unknown` (exit 1) means the result could not be verified. Inspect the pane before retrying; the CLI does not retry.\n\nIf you select another view while a managed switch is pending, the App remembers only the most recent target. An earlier waiting request returns `refused` with code `superseded` under its own attempt ID. The in-flight request keeps its own result. After it settles, the App checks the latest target against the same pane, Pi session, writer and Core connection before switching. An unconfirmed predecessor does not start another switch.\n\nThe App waits at most 44 seconds to verify each switch. A queued request can wait for the earlier switch first. A version 2 Stereo View return to TUI ends as `unknown` after 8 seconds with no reply, or after 16 seconds from its reservation if the return has not completed. If the renderer is still working, you can try the normal TUI switch again. The timeout also makes Force TUI available as an explicit choice. With version 3, a return recorded as unconfirmed stays tied to that attempt. Reconnecting or reloading the renderer does not clear that status. A later confirmed failure releases it once any Core transition ends. By contrast, reloading while the App is still waiting for the renderer ends that active request as `unknown`; it does not create a retained status.\n\nAn `unknown` result alone does not enable Force TUI. A new connection clears recovery offered for a temporary outage, but a broken or missing renderer can still qualify.\n\nWith an older Stereo View that cannot confirm its renderer, the real switch into GUI v2 still runs, but the CLI returns `unknown` when the GUI v2 route attaches. An interactive attach does not show a failure toast for an unconfirmed legacy renderer. A return to TUI can still report `committed` if the App verifies the destination.\n\nFor an eligible, visible GUI v2 pane, `herdr-app do pane.view '{\"view\":\"tui\",\"recover\":true}'` opens the same native confirmation as **Pane actions (⋯) → Force TUI…**. `recover: true` is only valid with `view: \"tui\"`. `{\"ok\":true}` (exit 0) means the confirmation is open. It does not authorize or send Force TUI, start a switch attempt, or report its outcome. If confirmation cannot be opened, the CLI exits 1 with an `error` or `refused` result.\n\nOnly confirming **Force TUI** in the App sends the request. Pi reopens the same saved session in TUI and keeps its history. Force TUI can discard an unsent GUI v2 draft and pending attachments and interrupt a running turn. If the App cannot verify that Force TUI completed, inspect the pane. Do not send another Force request while the first one may still take effect. If the App confirms that Force was not sent, you can use the normal TUI control once GUI v2 is ready again."),
    cmd("pane.open_switch_review", &[req("ref")], "Open the review identified by a current pane-switch refusal. The reference is opaque and expires when that refusal changes."),
    cmd("pane.go", &[req("direction")], "Focus the pane or focusable mod to the \"left\", \"right\", \"up\" or \"down\"."),
    cmd("pane.resize", &[req("direction"), opt("pane"), opt("px")], "Move the border of a pane (default: the focused one) \"left\", \"right\", \"up\" or \"down\" by px (default 40), like dragging the divider."),
    cmd("pane.header_height", &[opt("pane"), opt("px")], "Give a pane's header (default: the focused pane's) the height px, from the pane header mod that draws in it, so a footer can grow with its content. The layout's header height is the least it gets and its max_height (default 400) the most; px null or missing takes the request back. The request is kept for this running app, not saved, and ends with the header mod's copy (a layout switch, a mod reload, a closed pane). Returns {px}: the height the header now has."),
    cmd("pane.swap", &[opt("direction"), opt("pane"), opt("target")], "Swap a pane (default: the focused one) with its neighbor in a direction, or with another pane of its tab (target). Give exactly one of direction or target."),
    cmd("mod.peek", &[req("mod"), req("terminal"), req("props"), opt("name"), opt("entry")], "Open a new mod instance in a peek for a running terminal with a tab. props is an object; name is the tab title and entry identifies a review in project-spaces.waiting-forms. Open as tab moves the same instance into the owner’s group. Invalid requests leave the current peek open."),
    cmd("mod.peek.keep", &[], "Move the open mod peek into a tab in its owner’s group without reloading it."),
    cmd("terminal.peek", &[req("terminal"), opt("view"), opt("flowId")], "Peek at a running terminal over the tab, with keep-as-tab and close controls. To open a specific ask form, pass view: \"ask\" and its non-empty flowId together. The terminal must have a GUI v2 route and Stereo View."),
    cmd("terminal.peek.fit", &[req("terminal"), req("flowId"), req("height"), opt("width")], "Report the natural ask-form content height in DIP and optionally its natural form-box width in design DIP at zoom 1 (including the form's padding, excluding the App header and borders). The App adds the peek header and borders, caps the width at the viewport, and caps the height at 80% of the window height. A report without width keeps the old width. Only a report for the currently open terminal and flow changes the size; invalid or stale reports are ignored."),
    cmd("terminal.show", &[opt("terminal"), opt("pane")], "Show a terminal in a pane for now, in place of its own (no terminal: back)."),
    cmd("terminal.select_all", &[opt("terminal")], "Select a terminal's whole screen and scrollback (default: the focused one), ready to copy. On the alternate screen, select only that screen."),
    cmd("terminal.select", &[opt("terminal"), opt("at"), opt("to"), opt("mode")], "Start a terminal selection (default: the focused one), replacing the old selection. at defaults to \"cursor\" or takes {row, col}: zero-based cells, rows from the top of the history including the active screen. mode is \"cell\" (default), \"word\" or \"line\" (like double/triple click). With to: {row, col}, the endpoints are exact and the view follows to. Line mode with to selects whole screen rows. Mods read the inclusive endpoints from focused().selection or terminals(); selection.end is the moving end."),
    cmd("terminal.adjust_selection", &[opt("terminal"), req("direction")], "Move the selection's moving end: left, right, up, down, page_up, page_down, home, end, line_start or line_end. The view follows the moving end. Fails if there is no selection. Defaults to the focused terminal."),
    cmd("terminal.clear_selection", &[opt("terminal")], "Clear a terminal's selection (default: the focused one)."),
    cmd("terminal.copy", &[], "Copy the focused terminal's selection. With nothing selected, that key goes to the program."),
    cmd("terminal.scroll", &[opt("lines"), opt("pages"), opt("to"), opt("terminal")], "Scroll a terminal's view of its history (default: the focused one). Give exactly one of: lines (a whole number; negative goes up, toward history), pages (a number, fractions allowed; one page is the terminal's rows), to: \"top\" (oldest history) or \"bottom\" (the live screen). This scrolls Herdr's view, not the program."),
    cmd("terminal.send_key", &[req("keys"), opt("terminal")], "Send one key in keys.json syntax, such as ctrl-b, to a terminal (default: the focused one). It uses the program's current keyboard mode and goes through the same connection as typing. The terminal must have a view."),
    cmd("terminal.paste", &[], "Paste into the focused terminal (copied files as if dropped; an image alone as terminal.paste_image pastes it)."),
    cmd("terminal.paste_image", &[], "Ctrl+V: send the clipboard image to a remote terminal, with a smaller preview and a source reference if it exceeds the transfer limit. On Windows, otherwise paste clipboard text; on other systems, pass the key to the terminal."),
    cmd("terminal.search", &[], "Search the focused terminal's screen and scrollback; the find bar and query stay with that terminal."),
    cmd("link.open", &[req("target"), opt("terminal"), opt("space"), opt("cwd"), opt("system")],
        "Open a link as clicking it in a terminal does: a URL, or a file or folder path (`:42` or `:42:7` after it names a line and column) on the terminal's machine, relative to cwd (default: the terminal's folder). terminal: the terminal it came from (an address, or the id on its machine with space naming its space there); tabs opened for an agent's link belong to that agent. A mod waiting in nextLink() shows it in a tab; otherwise, or with system true, the system's program opens it."),
    cmd("agent.focus", &[req("terminal")], "Show an agent (sub-agents too)."),
    cmd("agent.next", &[], "Show the next agent, in the order the agents list shows them."),
    cmd("agent.prev", &[], "Show the previous agent."),
    cmd("agent.select", &[req("index")], "Show an agent by position (1 = first), in the same navigation order as `agent.next`."),
    cmd("layout.switch", &[opt("name")], "Show a layout (layouts/<name>.json), or the next one."),
    cmd("layout.clone", &[req("name"), opt("as")], "Duplicate and show a layout, using the requested destination or the next available copy name."),
    cmd("mod.clone", &[req("name"), opt("as")], "Duplicate a mod as <name>-copy (or as)."),
    cmd("layout.set", &[req("layout")], "Replace a personal layout tree; shipped layouts accept only click/look fields (not structure)."),
    cmd("layout.toggle", &[req("id")], "Hide or show a layout node."),
    cmd("layout.show", &[req("id")], "Show a layout node."),
    cmd("layout.hide", &[req("id")], "Hide a layout node."),
    cmd("layout.resize", &[req("id"), opt("px"), opt("weight")], "Size a layout node."),
    cmd("layout.select", &[req("stack"), req("child")], "Show one child of a stack."),
    cmd("layout.reset", &[opt("name")], "Reset a shipped layout and its clicks (the old file is kept aside)."),
    cmd("mod.open", &[req("name")], "Toggle a mod as the overlay its mod.json describes; calling again closes it."),
    cmd("overlay.close", &[opt("id")], "Close an overlay by its id or mod name (default: the top dialog or popup, else the front window); an error if none is open."),
    // The app.
    // User-owned Pi agents and workflow choices.
    cmd("machine.list", &[], "List this app's local core and configured non-temporary remote machines, including disconnected machines. Returns local {name, id} and machines [{name, id, state}]."),
    cmd("agent.list", &[opt("space"), opt("machine")], "List Pi agents in the running app, optionally in an exact space or on one machine (empty string: this computer). Returns stable terminal, space and tab ids, current PID and Pi session, and startup state."),
    cmd("agent.inspect", &[req("terminal"), opt("lines"), opt("screen")], "Inspect an exact terminal address: Pi timeline, current identity, question and error. Set screen true for the full terminal screen and 0–400 history lines (default 80), or false for metadata only. An unavailable Pi returns an error; reload its integration."),
    cmd("agent.history", &[req("terminal"), opt("query"), opt("caseSensitive"), opt("before"), opt("limit")], "Read the current Pi session branch. Page before an exclusive item index (default end), limit 1–50 (default 20). Query searches literal text, at most 200 characters, newest matches first; caseSensitive defaults to false."),
    cmd("agent.descendants", &[opt("terminal")], "List the agents below an exact terminal, at any depth, by their recorded owner: the terminal, name, parent, depth, relation (subagent, replica, tamed, unclassified), state (live, asleep, waking, finished), status, exited, orphan (the owner is gone), PID and Pi session. Returns the target and its descendants; without a terminal, every owned agent flat. Read-only; changes no ownership."),
    cmd("agent.rename", &[req("terminal"), req("pid"), req("session"), req("name")], "Rename the exact live, saved Pi session and return Pi's confirmed name. Does not type, interrupt or wake the agent."),
    cmd("agent.send", &[req("terminal"), req("pid"), req("session"), req("message")], "Send a message to the inspected Pi agent. Rejects changed identities, agents still starting, and blocked user questions; never forces input."),
    cmd("agent.stop", &[req("terminal"), req("pid"), req("session")], "Interrupt the inspected Pi agent with its stop key. Does not kill it or escalate; returns the observed outcome."),
    cmd("agent.remove", &[req("terminal"), req("pid"), req("session")], "Close the inspected Pi agent's dedicated single-pane tab, ending the agent if needed. If the matching Pi has finished and its tab is already gone, removal succeeds. Rejects changed identities and tabs with sibling panes."),
    cmd("agent.park", &[req("terminal"), req("pid"), req("session"), req("revision")], "Close the caller's own idle sub-agent or replica for good and keep a bookmark of it, so its owner can restore it later on the same Pi session. Only the recorded owner at that revision may park; a claimed or user-started agent, an agent in a split tab, one with live descendants, running work, an open task or no reopenable Pi session is refused with its cause and the blocking items, and nothing is closed. Agents only: the user closes an agent from the App."),
    cmd("agent.parked", &[opt("owner")], "List parked bookmarks: an agent sees its own; the user sees every owner's, or one owner session's with owner, and a bookmark whose owner has no live Pi is marked ownerClosed. Never returns the recovery command or environment."),
    cmd("agent.restore", &[req("id"), opt("requestId"), opt("message")], "Start a parked agent again from its bookmark on the same Pi session, in a new unfocused space named after it. An agent restores its own bookmark and owns the result with the bookmark's relation; the optional message is its first task, tagged with the sender. The user restores any bookmark as a user-owned agent; its owner can claim it with tame. Refused while any live terminal runs that session, when its machine, folder or session file is gone, or while another restore of it runs. A repeated requestId is the same restore."),
    cmd("agent.parked.forget", &[req("id")], "Delete a parked bookmark for good (the Pi session file stays on disk). Refused while it is being restored."),
    cmd("workflow.get", &[], "Read the persisted workflow profiles: each one's id, name, description of when to use it, primary model, startup-only fallback model, and thinking level."),
    cmd("workflow.snapshot", &[req("profile"), opt("machine")], "Prepare one saved workflow profile for launch on a machine (empty string: this computer). Returns model settings and an opaque snapshot reference, never its body."),
    cmd("workflow.set", &[req("profile"), opt("model"), opt("fallbackModel"), opt("thinking"), opt("name"), opt("description")], "Update one workflow profile atomically; omitted fields stay. Models use provider/model ids; pass fallbackModel null to disable it. The name stays non-empty; description \"\" or null clears it. Existing agents keep their model."),
    cmd("workflow.add", &[req("id"), req("name"), req("model"), opt("description"), opt("fallbackModel"), opt("thinking")], "Add a workflow profile. Its id is unique lowercase kebab-case, such as review or quick-fix; thinking defaults to high. Returns all profiles."),
    cmd("workflow.remove", &[req("profile")], "Remove a workflow profile; the last one can go too. Running agents keep their model. Returns the remaining profiles."),
    cmd("workflow.models", &[opt("machine")], "Read Pi's configured model scope on one machine without a running Pi (default: the selected space's; empty string: this computer). Returns a cached snapshot with loading, diagnostics and errors, supplemented by current live Pi catalogs, plus extension installation status. Model selection does not prove launch availability."),
    cmd("workflow.open", &[], "Open Settings → Workflow."),
    cmd("app.help", &[], "Toggle the keys dialog."),
    cmd("app.welcome", &[], "Show the welcome again."),
    cmd("app.whats_new", &[], "Show what this release brought (it opens once by itself after an update)."),
    cmd("app.feedback", &[opt("message"), opt("from")], "Draft feedback for the person to review and send (from: person or agent)."),
    cmd("app.palette", &[], "Toggle the command palette: every command by name, with its key; calling again closes it."),
    cmd("app.settings", &[opt("section")], "Open or raise Settings. Sections are look, machines, integrations, workflow, alerts, updates, privacy, and keyboard (macOS only). `pi` opens Pi extensions; `pi:<extension id>` opens one extension. Pi extensions starts in Global on the focused pane's machine, or on this computer when no pane is focused. `account` opens Account (the credentials of the focused Pi's machine), `account:<page>` one of its pages. `mod:<mod name>` opens the page of a running mod that declares settings (for the sidebar, `mod:project-spaces`)."),
    cmd("app.check_updates", &[], "Look for a newer Herdr and herdr-core now, even when automatic checks are off."),
    cmd("app.download_update", &[], "Download an available Herdr update and stage it for restart."),
    cmd("app.test_notification", &[], "Send a test system notification now (macOS asks for permission the first time)."),
    cmd("app.update_core", &[], "Update herdr-core to its latest release of this generation; terminals keep running."),
    cmd("app.reset", &[], "The escape hatch: set the shown layout and keys aside, back to the default screen."),
    cmd("app.theme", &[req("name")], "Use a theme (a preset or themes/<name>.json)."),
    cmd("app.zoom_in", &[], "Make everything bigger."),
    cmd("app.zoom_out", &[], "Make everything smaller."),
    cmd("app.zoom_reset", &[], "Back to normal size."),
    cmd("app.update", &[], "Schedule a relaunch into the downloaded update. An ok reply means the relaunch was scheduled, not that the new App is running. Terminals keep running."),
    cmd("app.restart", &[], "Restart Herdr without requiring a downloaded update (your terminals keep running)."),
    cmd("app.quit", &[], "Quit (macOS)."),
    cmd("app.hide", &[], "Hide the app (macOS)."),
    cmd("app.hide_others", &[], "Hide other apps (macOS)."),
    cmd("app.show_all", &[], "Show all apps (macOS)."),
    cmd("window.close", &[], "Close the window (on Linux, quits)."),
    cmd("window.minimize", &[], "Minimize the window."),
    cmd("window.maximize", &[], "Maximize the window, or back."),
];

/// The test surface (LPT-2304, docs/test-surface.md): structured input and read-back
/// for isolated test Apps. Not part of `COMMANDS`: they exist only when the App was
/// started with `HERDR_TEST_INPUT=1`; otherwise `do` refuses them and `commands`
/// does not list them.
pub const TEST_COMMANDS: &[Command] = &[
    cmd("ui.pointer", &[req("action"), req("x"), req("y"), opt("button"), opt("modifiers"), opt("dx"), opt("dy"), opt("unit"), opt("to"), opt("steps"), opt("settle_ms")],
        "Test input: move the pointer, press or release a button, click, double-click, wheel or drag inside the window, with no OS cursor. action: move, down, up, click, dblclick, wheel or drag. x, y: pixels of the window's client area, as in `herdr-app shot` frames (physical pixels). button: left (default), right or middle. modifiers: a list of ctrl, shift, alt, win held for the action. wheel: dx, dy (positive dy: wheel away from you) in unit lines (default) or pixels. drag: to {x, y}, steps (default 8) intermediate moves. click, dblclick, wheel and drag move to x, y first. Waits one frame after each event, then settle_ms (default 0, at most 5000). Returns {ok, events}."),
    cmd("ui.key", &[opt("keys"), opt("text"), opt("settle_ms")],
        "Test input: press keys in the focused element, with no foreground window. keys: one or more keystrokes separated by spaces, in keys.json syntax (enter, escape, right, ctrl-shift-p); each is a key down and a key up. text: type this text instead. Give exactly one of keys or text. Waits one frame after each key, then settle_ms (default 0, at most 5000). Returns {ok, events}."),
    cmd("window.resize", &[req("width"), req("height")],
        "Test input: set the window's client size in physical pixels, as in `herdr-app shot` frames, and wait until it is reached. Returns window.state, or an error with it when the size was not reached."),
    cmd("window.state", &[],
        "Test input: read the window: client and logical size, render scale and DPI, whether the scale override is armed, maximized, fullscreen, minimized and active."),
    cmd("app.test_scale", &[req("factor")],
        "Test input: switch the render scale of this window in place (1.0, 1.25, 1.5 or 1.75), as a move between monitors would, without changing the OS. The App must have been started with HERDR_TEST_SCALE_FACTOR set to one of them. Windows only. Returns window.state."),
    cmd("ui.tree", &[opt("role")],
        "Test input: list the elements of the last drawn frame that have an accessibility role, with id, role, label, value, state and bounds in pixels of the client area (the grid of `herdr-app shot` and ui.pointer). role: only elements with this role in snake_case (button, radio_button, tab, switch). Returns {client, count, nodes}."),
    cmd("ui.find", &[opt("id"), opt("label"), opt("contains"), opt("role"), opt("nth")],
        "Test input: find drawn elements by accessibility id (exact), label (exact), contains (text in label, value, description or tooltip) and role (snake_case); give at least one. nth picks one match (0 is the first). Returns {count, matches} with bounds and center in client pixels; none found is count 0, not an error."),
    cmd("ui.click", &[opt("id"), opt("label"), opt("contains"), opt("role"), opt("nth"), opt("button"), opt("modifiers"), opt("double"), opt("settle_ms")],
        "Test input: click the center of one element found as in ui.find, as ui.pointer would (moves there first, no OS cursor). Fails when no element or several (without nth) fit. button: left (default), right or middle. double: true double-clicks. Returns {ok, events, element, point}."),
    cmd("ui.hover", &[opt("id"), opt("label"), opt("contains"), opt("role"), opt("nth"), opt("settle_ms")],
        "Test input: move the pointer to the center of one element found as in ui.find, so hover state and tooltips show; no OS cursor. Returns {ok, events, element, point}."),
    cmd("ui.wait", &[opt("id"), opt("label"), opt("contains"), opt("role"), opt("nth"), opt("until"), opt("timeout_ms")],
        "Test input: wait for an element found as in ui.find. until: present (default), absent, or stable (present with the same bounds for 100 ms, so an animation has ended). timeout_ms: default 3000, at most 30000. Returns {ok, waited_ms, element} (element absent for absent), or an error naming what was last seen."),
    cmd("ui.notify", &[req("title"), opt("body"), opt("level"), opt("timeout_ms")],
        "Test input: show a notice as a mod's notify() or an alert would (a card in the sidebar, or a toast when the sidebar is narrow), so its controls can be found and clicked. level: info (default), success, warning or error. timeout_ms: how long it stays (default as for any notice). Returns {ok, id}."),
];

pub fn find(name: &str) -> Option<&'static Command> {
    COMMANDS.iter().find(|c| c.name == name)
}

/// A test-surface command by name, whether or not the gate is open.
pub fn find_test(name: &str) -> Option<&'static Command> {
    TEST_COMMANDS.iter().find(|c| c.name == name)
}

/// A key's `name:value` shorthand: the value fills the first argument (a
/// number fills `index` when there is one).
pub fn shorthand(c: &Command, value: &str) -> Value {
    let index = value
        .parse::<u64>()
        .ok()
        .filter(|_| c.args.iter().any(|a| a.name == "index"));
    match (index, c.args.first()) {
        (Some(i), _) => json!({ "index": i }),
        (None, Some(a)) => json!({ a.name: value }),
        (None, None) => Value::Null,
    }
}

/// Reject misspelled arguments before a command can use its current-target default.
/// Null is the argument-free form used by keys and mods.
pub fn validate_args(c: &Command, args: &Value) -> Result<(), String> {
    let valid = if c.args.is_empty() {
        "none".into()
    } else {
        c.args.iter().map(|a| a.name).collect::<Vec<_>>().join(", ")
    };
    match args {
        Value::Null => Ok(()),
        Value::Object(args) => {
            let unknown: Vec<_> = args
                .keys()
                .filter(|key| !c.args.iter().any(|a| a.name == key.as_str()))
                .map(String::as_str)
                .collect();
            if !unknown.is_empty() {
                return Err(format!(
                    "{}: unknown argument(s): {}; valid arguments: {valid}",
                    c.name,
                    unknown.join(", ")
                ));
            }
            for (key, value) in args {
                if matches!(
                    key.as_str(),
                    "id" | "pane" | "space" | "group" | "terminal" | "target" | "app" | "for" | "tab"
                ) && !value.is_string()
                    && !value.is_null()
                {
                    return Err(format!(
                        "{}: argument {key} must be a string (or null to omit it)",
                        c.name
                    ));
                }
            }
            Ok(())
        }
        _ => Err(format!(
            "{}: arguments must be an object; valid arguments: {valid}",
            c.name
        )),
    }
}

/// The first required argument that's missing (an empty string counts as missing).
pub fn missing(c: &Command, args: &Value) -> Option<&'static str> {
    c.args
        .iter()
        .filter(|a| a.required)
        .map(|a| a.name)
        .find(|k| match args.get(k) {
            None | Some(Value::Null) => true,
            Some(Value::String(s)) => s.trim().is_empty(),
            _ => false,
        })
}

/// The list as data, for `herdr-app commands` and mods.
pub fn listing() -> Value {
    listing_for(crate::test_surface::enabled())
}

/// `listing` with the test gate given: the test commands are listed only when it is open.
fn listing_for(test_gate: bool) -> Value {
    let tests: &[Command] = if test_gate { TEST_COMMANDS } else { &[] };
    Value::Array(
        COMMANDS
            .iter()
            .chain(tests)
            .map(|c| {
                let args: Vec<Value> = c
                    .args
                    .iter()
                    .map(|a| json!({ "name": a.name, "required": a.required }))
                    .collect();
                json!({ "name": c.name, "args": args, "about": c.about })
            })
            .collect(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The guide agents read (written to the home folder) names every command.
    #[test]
    fn the_guide_names_every_command() {
        let guide = include_str!("../defaults/AGENTS.md");
        let missing: Vec<&str> = COMMANDS
            .iter()
            .map(|c| c.name)
            .filter(|n| !guide.contains(&format!("`{n}")))
            .collect();
        assert!(
            missing.is_empty(),
            "defaults/AGENTS.md (## Commands) doesn't name: {missing:?}"
        );
    }

    #[test]
    fn unknown_arguments_are_rejected_for_every_command() {
        for c in COMMANDS {
            let error = validate_args(c, &json!({ "typo": "target" })).unwrap_err();
            assert!(error.contains(c.name), "{error}");
            assert!(error.contains("unknown argument(s): typo"), "{error}");
            assert!(error.contains("valid arguments:"), "{error}");
            assert!(validate_args(c, &Value::Null).is_ok());
            assert!(validate_args(c, &json!({})).is_ok());
            assert!(validate_args(c, &json!(["target"])).is_err());
            let args: serde_json::Map<String, Value> = c
                .args
                .iter()
                .map(|a| (a.name.into(), json!("target")))
                .collect();
            assert!(validate_args(c, &Value::Object(args)).is_ok());
        }
        let close = find("space.close").unwrap();
        assert_eq!(
            validate_args(close, &json!({"space": "X", "confirmed": true})),
            Err("space.close: unknown argument(s): space; valid arguments: id, confirmed".into())
        );
        assert!(validate_args(close, &json!({"id": "X", "confirmed": true})).is_ok());
    }

    #[test]
    fn malformed_targets_cannot_fall_back_to_the_current_work() {
        for (name, arg) in [
            ("tab.close", "id"),
            ("pane.close", "pane"),
            ("space.close", "id"),
            ("tab.new", "space"),
            ("terminal.show", "terminal"),
            ("pane.view", "pane"),
            ("pane.view", "terminal"),
            ("pane.swap", "pane"),
            ("pane.swap", "target"),
            ("app.open", "for"),
            ("app.beside", "tab"),
            ("app.apart", "pane"),
        ] {
            let c = find(name).unwrap();
            for value in [json!(123), json!(false), json!([]), json!({"id": "target"})] {
                let error = validate_args(c, &json!({arg: value})).unwrap_err();
                assert!(error.contains(name) && error.contains(arg), "{error}");
            }
            // Null keeps its existing omitted-argument meaning for optional targets.
            for value in [Value::Null, json!("target")] {
                assert!(validate_args(c, &json!({arg: value})).is_ok());
            }
        }
    }

    #[test]
    fn test_commands_are_listed_only_when_the_gate_is_open() {
        let names = |list: Value| -> Vec<String> {
            list.as_array().unwrap().iter().map(|c| c["name"].as_str().unwrap().to_owned()).collect()
        };
        let closed = names(listing_for(false));
        assert_eq!(closed.len(), COMMANDS.len());
        assert!(TEST_COMMANDS.iter().all(|c| !closed.contains(&c.name.to_owned())));
        let open = names(listing_for(true));
        assert_eq!(open.len(), COMMANDS.len() + TEST_COMMANDS.len());
        assert!(TEST_COMMANDS.iter().all(|c| open.contains(&c.name.to_owned())));
        // The ordinary list is untouched, in order.
        assert_eq!(&open[..closed.len()], &closed[..]);
    }

    #[test]
    fn test_commands_reject_misspelled_arguments_too() {
        for c in TEST_COMMANDS {
            let error = validate_args(c, &json!({ "typo": 1 })).unwrap_err();
            assert!(error.contains(c.name) && error.contains("unknown argument(s): typo"), "{error}");
            assert!(validate_args(c, &Value::Null).is_ok());
            assert!(validate_args(c, &json!([1])).is_err());
        }
    }

    #[test]
    fn names_are_unique_and_shorthand_fills_the_first_argument() {
        let mut names: Vec<&str> = COMMANDS.iter().map(|c| c.name).collect();
        names.sort();
        names.dedup();
        assert_eq!(names.len(), COMMANDS.len());
        assert_eq!(
            shorthand(find("tab.select").unwrap(), "3"),
            json!({ "index": 3 })
        );
        assert_eq!(
            shorthand(find("agent.select").unwrap(), "3"),
            json!({ "index": 3 })
        );
        assert_eq!(
            shorthand(find("pane.split").unwrap(), "right"),
            json!({ "direction": "right" })
        );
        let view = find("pane.view").unwrap();
        assert_eq!(shorthand(view, "toggle"), json!({ "view": "toggle" }));
        assert_eq!(missing(view, &json!({})), Some("view"));
        assert_eq!(missing(view, &json!({ "view": "gui" })), None);
        let move_ = find("space.move").unwrap();
        assert_eq!(
            missing(move_, &json!({ "id": " ", "index": 1 })),
            Some("id")
        );
        assert_eq!(missing(move_, &json!({ "id": "sp1", "index": 1 })), None);
        // Names are optional: none is Herdr's automatic one.
        assert_eq!(missing(find("space.new").unwrap(), &json!({})), None);
    }
}
