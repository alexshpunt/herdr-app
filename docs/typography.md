# Typography contract

Herdr App resolves the fonts for the active layout. Native code uses `ui_scale::typography()`; mods use `typography()` from `herdr`. `uiText`, `uiSize`, `uiPixels`, and `settings()` keep their existing behavior. Use `uiSize` for layout dimensions, not to choose a font size.

## Global preferences and layout precedence

| Category | Saved fields in `settings.json` | Rules |
| --- | --- | --- |
| Interface | `ui_font`, `ui_font_size`, `ui_font_size_unit` | The active root layout's `ui_font` overrides the Global family. Size is Global, in points on every platform, with the existing `pt` marker. The loader still migrates unmarked legacy pixel sizes once. Family and size default to Geist and 9.75 pt. Leading is not editable. |
| Terminal | `font`, `font_size`, `font_weight`, `font_weight_bold`, `terminal_line_height`, `terminal_cell_width` | The active root layout overrides each field independently. Size is in points on Windows and DIP elsewhere. The grid retains the existing fallback, shaping, pitch and rounding. |
| Chat, Activity, Code | `typography.<category>.family`, `.size`, `.line_height` | Category names are `chat`, `activity` and `code`. Size is in points on Windows and DIP elsewhere (6–24). Line height is a multiple of the role's size (1–2). Chat and Activity inherit Interface family and base size; Code inherits Terminal family and base size. Each field inherits independently. Category line heights default independently: Chat 1.55, Activity and Code 1.45. No layout or pane override for these three categories. |

Inheritance starts from the **resolved** parent. For example, Chat's family follows a parent Interface family set by the active layout. A Global Interface family Apply does not change it until that layout override is removed. `categories[category].provenance` gives the origin of each field as `source: "layout" | "global" | "default"`, `layout` (the active layout name if applicable), and `inheritedFrom` for inherited family or size. `sizeUnit` describes the source value; `editSizeUnit` describes a new override. `requestedFamily` retains the saved name: `fallback: "bundled"` means the grid or Code uses JetBrains Mono; `"platform"` means the family name is still passed to the renderer for platform fallback. Fallback never rewrites preferences.

The Fonts editor uses `fontSettings({action: "read"})` to capture a sparse Global preference object. Pass a copy to `fontSettings({action: "preview", draft})` to resolve it against the current layout without writing or invalidating the App. A draft result has `revision: null`. Delete an individual field to reset it, a category object to reset that category, or pass `{}` to reset all font preferences. Omitted values never persist as inherited values. The editor accepts plain records and rejects nulls, non-finite numbers, arrays, non-record objects and unknown font fields rather than treating them as resets. `fontSettings({action: "apply", before, draft})` checks `before` against the file, even for a no-op, and leaves the applied snapshot alone on failure. To undo the last Apply, send the same preferences in reverse. The App keeps their exact previous JSON values in memory until Undo, another Apply, or exit. Undo refuses if a saved font field changed or was added or removed after Apply. It accepts equivalent JSON spelling (for example, `9e0` and `9`) and restores the original font value bytes. Undo keeps a point-unit marker added by reload when neither version had an Interface size, and does not restore unrelated settings. Unedited top-level values keep their original JSON representation, including legacy families, size units and grid settings. A no-op is not a write.

The built-in **Settings › Look › Fonts** page edits a separate draft. The real App and the Look card use the applied snapshot until Apply. The existing direct Interface and Terminal controls in Look still apply immediately. The Fonts editor's read and preview responses also carry `terminalCell.widthDip` and `heightDip`: the live renderer's cell pitch measured at the window's current render scale and App zoom, then divided by App zoom for use in the static specimen. Fit scales the entire 1280 × 800 specimen; 100% uses its original DIP size. The specimen does not start a terminal session. The family menu searches local installed families, with the reset option first. It uses the platform face's OpenType fixed-pitch flag to place a family in Monospace; other or unclassified families go in Other fonts.

## Reading a role

```js
import { typography } from "herdr";

const type = typography();
const role = type.roles["chat.body"];
// Native GPUI mod node: .font_family(role.family).text_size(role.sizeDip)
//   .font_weight(role.weight).line_height(role.lineHeight)
```

Use `typography("chat.body")` for one role and `typography("weights")` for the shared weights. A mod that uses several roles or needs the revision should capture the snapshot once per render or measurement pass. After a successful change, the App refreshes mounted mod copies in place (including copies in background panes). On a different `revision`, recalculate any memoized font metrics, text layout or row heights that the mod owns; leave selection, scroll position and component state intact. Appearance and monitor-scale changes do not advance the typography revision. App zoom does, although the role's DIP numbers stay the same. A newly mounted mod reads the latest snapshot on its first render.

Sizes and lengths in a role are fractional **DIP at App zoom 1**. Point values become DIP at `96 / 72` before any role multiplier. Numeric GPUI mod text sizes and `ansi_rows` numeric font sizes and row heights already apply App zoom. A GPUI mod `.line_height(number)` takes a **multiplier**; `.line_height(role.lineHeightDip + "px")` takes an absolute pre-zoom DIP length. Pass matching family, size, weight and line height to measurement and paint. Native GPUI code that takes zoomed logical pixels should multiply DIP by `typography().zoom` once. The existing native line layout rounds the line box; the resolver does not round it first. Screen scale converts logical pixels to device pixels after zoom. Do not feed monitor scale or zoom back into the role. For a live HTML page whose WebView is not already zoomed by the App, apply App zoom to the CSS font size once and keep relative leading unitless; preserve authored styles by writing only low-specificity defaults for Chat prose and Code data.

`code.inline` supplies the font family, size and weight only. Leave its line box to the surrounding prose. `terminal.grid` provides the face and em size, with `terminalGrid` providing weights, grid multipliers, symbol family and shaping flags; there is no non-grid line height on this role. Actual grid metrics come from the terminal renderer at the current display scale. `weights.body`, `.medium`, `.label` and `.strong` carry shared semantic weights, including authored emphasis.

## Role keys

| Use | Roles |
| --- | --- |
| Chrome and pane | `chrome.title`, `chrome.tab`, `chrome.badge`, `pane.title`, `pane.context`, `pane.badge` |
| Sidebar | `sidebar.item`, `sidebar.group`, `sidebar.detail`, `sidebar.caption`, `sidebar.badge`, `sidebar.alert`, `sidebar.quota` |
| Settings | `settings.title`, `settings.heading`, `settings.label`, `settings.control`, `settings.resetCount`, `settings.help`, `settings.source`, `settings.value`, `settings.code` |
| Chat | `chat.body`, `chat.table`, `chat.h1`, `chat.h2`, `chat.h3` (H3–H6), `chat.meta` |
| Activity | `activity.body`, `activity.section`, `activity.meta`, `activity.h1`, `activity.h2`, `activity.h3` |
| Composer | `composer.body`, `composer.meta`, `composer.section`, `composer.shell` |
| Code and Terminal | `code.inline`, `code.block`, `code.toolName`, `code.toolHint`, `terminal.grid` |

### Compatibility roles

Use these only when migrating an existing v1 surface without changing its typography. A null line value here means to keep that renderer's existing line behavior unless the role provides an explicit `lineHeightDip`.

| Role | Kept behavior | Source consumer |
| --- | --- | --- |
| `legacy.stereoChrome` | Interface face, 12 DIP | Stereo View `main.js` toolbar and history headings |
| `legacy.stereoHistory` | JetBrains Mono (the former `settings().font` read fell back because the host exports `font_family`), raw Terminal size clamped to 9–14 DIP, row pitch `round_tenths(size × 1.32 × grid line factor)` before the existing row snap | Stereo View `main.js` v1 history and scroll math |
| `legacy.stereoPreview`, `legacy.stereoPreviewMeta` | Interface face and DIP size, prose estimate `ceil(size × 1.45)`, metadata size minus 2 DIP | Stereo View `rpc-preview-view.js` non-Activity preview |
| `legacy.stereoPreviewCode` | Configured Terminal family, raw Terminal size treated as DIP (including Windows) | Stereo View `rpc-preview-view.js` non-Activity preview |
| `legacy.stereoDiagramLabel`, `legacy.stereoDiagramTitle` | Arial, 13 DIP, regular label and bold axis title defaults | Stereo View `reply-diagram-renderer.mjs` v1 generated diagram defaults (authored styles keep precedence) |
| `legacy.pasteBody`, `legacy.pasteMeta`, `legacy.pasteShell` | 12 DIP body and shell, 11 DIP metadata. Body and metadata use the old platform face: Segoe UI on Windows, `.SystemUIFont` on macOS, Noto Sans on Linux; shell uses the configured Terminal family | Paste Composer `main.js` legacy composer |
| `legacy.pasteRpcBody`, `legacy.pasteRpcShell` | Same families as legacy Paste body and shell, at 14 DIP | Paste Composer `main.js` legacy Stereo RPC route |
| `legacy.pasteAnswerMeta` | Same face as legacy Paste metadata, at 12 DIP | Paste Composer `main.js` legacy answer footer |
| `legacy.answerBody`, `legacy.answerMeta` | Segoe UI at 14 and 13 DIP respectively | Paste Composer `answer-window.js` detached legacy fallback |
| `legacy.win98Body`, `legacy.win98Dos`, `legacy.win98Splash` | Pixelated MS Sans Serif 11/13 and bold 14 for the splash; PxPlus IBM VGA 8x16 32/40 for DOS | Win98 `kit.js`, `dialog.js` |
| `legacy.win98Welcome`, `legacy.win98WelcomeTitle`, `legacy.win98HelpTitle` | Pixelated MS Sans Serif 22/26 regular and bold, 16/20 bold | Win98 `dialog.js` |
| `legacy.win98MineNumber`, `legacy.win98Stock` | Arial bold 14/14; Pixelated MS Sans Serif 32 | Win98 `mines.js`, `sol.js` |
| `legacy.feedbackJson`, `legacy.releaseNotes` | Interface face and 15 or 20 design-pixel line box | Feedback payload, release notes |
| `legacy.machineWarning`, `legacy.machineIntro`, `legacy.sidebarEmpty` | Interface face and 18, 19, or 18 design-pixel line box | Add Machine and shipped sidebar |
| `legacy.stepperGlyph`, `legacy.settingsList`, `legacy.workflowPrompt`, `legacy.settingsNavHint` | Interface face and 1.1× heading, 18, 20, or 16 design-pixel leading | Settings stepper, list input, prompt editor and navigation |

Win98 sizes above are design pixels: the theme applies its artwork scale and Small/Large Fonts multiplier. Its Small Fonts Terminal preference is 16 in the existing platform setting unit, not an Interface role.

## Native text and the browser

Pass roles to `TextView.markdown(id, markdown).typography({body, h1, h2, h3, inlineCode, blockCode, strongWeight, codeEmphasisWeight})` (or use `TextView.html`). Use stable document IDs and ancestor keys across a type change. The resolved inputs invalidate native shaping and measured row heights without rebuilding the document state or dropping logical selection. Fence and inline Code sizes may differ from prose; the inline span retains the prose line box.

`AnsiRows(lines, {role, boldWeight, foreground, palette, inverseBackground})` uses that role both to paint and to size the rows. Pass a role with an explicit line height. Both components keep their previous options for existing mods. An isolated live HTML preview uses Chat and Code roles; authored HTML and CSS stay in charge. The browser's ordinary URL tabs are unaffected.

## Literal guard

Run `bun run lint:typography` and `bun test scripts/typography.test.mjs`. The guard covers the shipped frames and mods, native App and Shell code, browser styles and the GPUI Kit renderer call sites. It checks sizes, families, weights and line heights, including locally aliased values. Author-supplied content, input preferences, platform primitives, and the central fallback definitions are not App styling decisions. Keep `scripts/typography-baseline.json` empty.

## Consumer fixture

[`fixtures/typography.json`](fixtures/typography.json) contains a complete Windows host payload in `snapshot`, with fixture settings and font catalogue as inputs. Use it as the value returned by a `typography()` test stub. `layoutCase` adds a root layout, demonstrates a missing mono family and gives the expected effective values and provenance for that case. Herdr App tests check the fixture against the production resolver. Values are logical, so consumer tests can reuse the same fixture at different monitor scales.
