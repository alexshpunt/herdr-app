# Test surface

Structured input and read-back for isolated test Apps (LPT-2304), so native checks need neither the OS cursor and keyboard nor the shared desktop. It is for stands that drive a throwaway App through `herdr-app do`, `status` and `shot`.

## The gate

Start the App with `HERDR_TEST_INPUT=1` (only the value `1` counts; it is read once at start). Without it:

- `herdr-app do ui.pointer --action click --x 0 --y 0` and the other test commands answer `error: ... is a test command: start this App with HERDR_TEST_INPUT=1 to use it`;
- `herdr-app commands` and the command palette do not list them;
- `herdr-app status` has none of the fields below.

The gate is an environment variable, like `HERDR_TEST_SCALE_FACTOR`, not a build feature. A release build with the gate off does no extra work: the commands are matched by name only when a control request names one, and nothing runs per frame.

Test commands run only through `herdr-app do` (the control socket). Keys, mods and the palette cannot run them.

## Commands

All coordinates are pixels of the window's client area, as in `herdr-app shot` frames (physical pixels at the current render scale); `window.state` reports that size as `client`. The App converts them to logical pixels with its own scale, the way the platform converts a real mouse position. `x` and `y` may be fractional. Take the size from `window.state` or a shot, not from Win32 `GetClientRect` in a script that is not DPI-aware: Windows virtualizes that size (1860x1020 for a 2790x1530 client at 150%).

| Command | Arguments | What it does |
|---|---|---|
| `ui.pointer` | `action` (`move`, `down`, `up`, `click`, `dblclick`, `wheel`, `drag`), `x`, `y`, `button` (`left` default, `right`, `middle`), `modifiers` (list of `ctrl`, `shift`, `alt`, `win`), `dx`, `dy`, `unit` (`lines` default, `pixels`), `to` (`{x, y}`, drag), `steps` (drag, default 8), `settle_ms` | Dispatches the mouse events into the window: no OS cursor, no foreground. `click`, `dblclick`, `wheel` and `drag` move to `x`, `y` first, as a hand does, so hover state and tooltips behave as with a real pointer. After each event it waits for one drawn frame, then `settle_ms` (at most 5000). Returns `{ok, events}`. |
| `ui.key` | `keys` or `text`, `settle_ms` | `keys`: space-separated keystrokes in keys.json syntax (`enter`, `right`, `escape`, `ctrl-shift-p`), each a key down and a key up. `text`: types the characters. Exactly one of the two. |
| `window.resize` | `width`, `height` | Sets the client size (physical pixels) and waits until it is reached. Refused while maximized or fullscreen. |
| `window.state` | none | Client and logical size, render `scale`, `dpi`, `scale_override_armed`, `maximized`, `fullscreen`, `minimized` (Windows), `active`. |
| `app.test_scale` | `factor` (`1.0`, `1.25`, `1.5`, `1.75`) | Switches the render scale of the open window in place, like a move between monitors; the OS is not touched. Needs the App to have started with `HERDR_TEST_SCALE_FACTOR` set to one of the four (see `vendor/PATCHES.md`, Win8). Windows only. |

### Finding elements

`ui.tree`, `ui.find`, `ui.click`, `ui.hover` and `ui.wait` read the last drawn frame's accessibility tree: every element with an accessibility role, with its id, label, state and bounds. The gate makes every frame build that tree as if a screen reader were connected (`vendor/PATCHES.md`, G15), so no assistive technology has to run. Bounds are in client pixels, the grid of a shot and of `ui.pointer`, so `center` of a found element is a point to click.

An element appears when its author gave it an `id` and a role. In a mod, `div().id("sidebar-view-hierarchy").role("radio_button").accessibility_label("Hierarchy")` is found by `id: "sidebar-view-hierarchy"`, by `label: "Hierarchy"` or by `role: "radio_button"`: the script `id` of an element with a role is its accessibility id, and `accessibility_label` is its label. An element without a role is not in the tree; add the annotation in the mod rather than looking for it by position. Elements with no drawn area (hidden, collapsed) are never found.

| Command | Arguments | What it does |
|---|---|---|
| `ui.tree` | `role` | Lists the drawn elements with `node`, `parent`, `id`, `role` (snake_case), `label`, `value`, `description`, `tooltip`, `toggled`, `selected`, `expanded`, `disabled`, `focused`, `bounds` and `center`. Returns `{client, count, nodes}`. |
| `ui.find` | `id`, `label`, `contains`, `role`, `nth` | `id` and `label` match exactly; `contains` matches text in the label, value, description or tooltip; `role` is snake_case (`button`, `radio_button`, `tab`, `switch`). Give at least one; all given must fit. Returns `{count, matches}`; no match is `count: 0`, not an error. `nth` returns only that match. |
| `ui.click` | selector as `ui.find`, `button`, `modifiers`, `double`, `settle_ms` | Clicks the center of the one element found, as `ui.pointer` would. Fails when none or several (without `nth`) fit, and says how many. Returns `{ok, events, element, point}`. |
| `ui.hover` | selector as `ui.find`, `settle_ms` | Moves the pointer to the center of the one element found, so hover state and tooltips show. |
| `ui.wait` | selector as `ui.find`, `until`, `timeout_ms` | `until`: `present` (default), `absent`, or `stable` (present with the same bounds for 100 ms, so an animation has ended). `timeout_ms`: default 3000, at most 30000. Returns `{ok, waited_ms, element}`; a timeout is an error that says what was seen. |
| `ui.notify` | `title`, `body`, `level`, `timeout_ms` | Shows a notice through the channel a mod's `notify()` uses, so its card (or toast) controls can be found and clicked, such as `Dismiss notice`. `level`: `info` (default), `success`, `warning`, `error`. Returns `{ok, id}`. |

`status` adds, with the gate open: `test_input`, `render_scale`, `sidebar` (`width` in logical pixels from the measured bounds, `frame_px` as in a shot, the layout `size` and `hidden`; null when the shown layout has no `sidebar` node), `sidebar_view` (`collection` or `hierarchy`, from the shared `sidebar.view` key the project-spaces mod keeps; null when no mod sets it), `theme` (`name`, `dark`), and `terminal_grid` (effective font and measured cell width, height, baseline and glyph inset in logical pixels, plus the active shaping flags).

## How it relates to posted window messages

Input goes through `Window::dispatch_event`, the call the platform's own input callback makes for every OS mouse and key message. A click here and a posted `WM_LBUTTONDOWN` reach the same handlers with the same events. What the posted path adds on top is OS state the App does not read for these events: the capture, the double-click timer and the real modifier state. `ui.pointer` counts clicks itself (`dblclick` sends click counts 1 and 2) and sends the held modifiers with each event.

Measured on the LPT-2273 sidebar-switch states (hover, tooltip, focus ring, click; widths 300 to 170, scales 100, 150, 175; 84 frames) on a private Windows desktop: the frames of a posted run and a `ui.*` run on the same build are equal apart from animation noise (spinners and clock text, which also differ between two posted runs) in 73 frames; the other 11 differ by a tooltip that sits 1 px off at 175% (a tooltip is anchored to the pointer, and the platform rounds a posted position to whole pixels of the window's own client size) or that is shown or not because the dwell time crossed the 500 ms tooltip delay, or by an 8 px strip of spinner rows in another animation phase. Time-sensitive checks should dwell well past or well short of the delay.

What still needs the visible desktop and its lock: the OS cursor shape and cursor position, real drag capture outside the window, IME, real focus and foreground behaviour, the clipboard, real DPI changes between monitors, frame timing on the visible monitor and adopted native windows (see LPT-2285). Take the desktop lock only for a step of that kind, for the step and not the run; everything else runs on a private desktop.

## The stand

`tools/stand` is the driver library and the two ported checks (the LPT-2273 sidebar-switch states and the LPT-2278 mod settings): it starts an isolated App with the gate on a private desktop of ZinPC (the machine runner of LPT-2292), finds, clicks and hovers elements by id, label and role, switches the render scale, takes the App's own shots and compares frames, all without the desktop lock. See [tools/stand/README.md](../tools/stand/README.md) for how to run it and how to write a scenario.
