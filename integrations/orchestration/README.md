# Herdr Pi orchestration

Settings → Integrations → Workflow controls registration and the panel. Off means no Herdr tools, deferred catalog entries, resource bridge or Herdr prompt section. Reload running Pi sessions after changing it; new sessions read the value immediately. The App writes `herdr-features.json` in each connected machine's Pi agent directory and synchronizes it again on reconnect. Missing files preserve the enabled default; invalid files disable the integration. Extensions stay installed, and re-enabling needs no reinstall.

Herdr App installs this extension on each connected machine. Pi discovers the managed entry point in `extensions/herdr-orchestration`. An App update switches that entry point to a complete revision under `herdr-orchestration-revisions` in Pi's agent directory. Running Pis keep using their original module files and IPC request script; `/reload` switches to the newly installed revision. Do not remove older revisions or the flat files from older installations while a Pi may still use them. No runtime dependency installation is needed.

Herdr resolves the target machine's Pi npm entrypoint and starts it directly with Node. This preserves the first task's quotes and newlines and lets the core verify Pi's actual PID. Agents started with a task finish as before; interactive chats can leave their pane open as a shell. A standalone binary or shell alias that cannot be resolved safely produces a launch error instead of guessing another command.

Three tools start agents. Use `agent`, from this extension, only when the user explicitly asks for a separate independent agent; the user owns it. Use `replicate` and `subagent`, from `pi-agent-herdr`, to delegate work whose result the caller needs. `replicate` copies the caller's conversation; `subagent` starts fresh. The caller follows and closes its helpers.

`agent` uses Pi's native deferred exposure in the `Herdr` namespace. Discover it through `tool_search` to start independent user-owned agents in visible App tabs. It takes a workflow profile ID; agents read `herdr:profiles` for the current profiles and their descriptions. Use the `pi-agent-herdr` extension's `read`, `search` and `write` on `herdr:` resources to find, inspect and message them, and its deferred `wait_for_agents` in the same `Herdr` namespace to wait until they stop working. `delete` on `herdr:<terminal>` closes an agent the caller started for itself or one the user asked it to close; other agents stay with the user in the App's UI or CLI.

## Interactive chats

When the App is connected directly to a Linux or WSL Core that advertises `exit_fallback`, `exit_fallback_ready`, and `exit_fallback_fenced_recovery`, a new App chat loads the target's interactive login profile, then replaces its launcher with Pi. The profile supplies PATH and toolchain managers. A first launch and a recovery before a session is saved both honor a profile's working-directory change. A chat reopened from **Previous sessions**, or recovered with a saved session, restores its configured working folder after loading the profile.

Core arms the shell when it creates the kept terminal. If a ready Pi quits or crashes, Core starts an interactive shell in the same terminal and consumes the recovery record. Loss of Core or the PTY holder instead uses Pi recovery. A recovered Pi confirms readiness after session startup. A deliberate quit also confirms readiness if it comes before that update; Pi does not clear a Core-owned fallback itself. The saved chat remains available in **Previous sessions** without treating the replacement shell as a live Pi.

The replacement Bash, Dash or Fish shell keeps Pi’s last working directory after loading its login startup files. That includes `sh` when it runs Dash. Zsh runs as a native interactive login shell without changing `ZDOTDIR`, `ENV` or startup options. It starts in Pi’s last working directory, but its login files can choose another directory.

On older Linux Cores and on SSH peers, fresh and reopened chats still use the shell-hosted launcher.

## Switching an interactive chat to GUI v2

In a supported pane, use **GUI v2** in the pane header to switch the saved chat, and **TUI** to return to the same session and pane. A disabled control explains what is missing or what must finish first. Save a new chat by sending a message before switching. Finish the current turn, answer any open dialog and send or clear a draft before changing views.

While the switch is pending, the pane shows **Opening GUI v2…**. Choosing **TUI** queues a return after the current switch succeeds; it does not cancel the switch. If the switch cannot be confirmed, check the pane before taking another action.

Running shell-hosted chats are not converted by an App restart or `/reload`. After updating the local Core, save the chat, quit Pi and reopen it from **Previous sessions**. SSH chats still use the shell-hosted launcher and can continue in TUI.

## Resume after a lost terminal

A Pi that owns a kept App terminal tells the core how to reopen it, never with its first task message. After the terminal's program is lost to a reboot, a stopped core or a lost holder, the core reopens that session in the terminal's folder. This works whether or not Workflow is on.

**With the core feature `recovery_record`** (hello feature, herdr-core LPT-2248) the Pi keeps a durable record with `terminal.keep {recover: {command, folder, env}, expect_revision}`:

- `command` is `node <pi cli> --session <session file> --model <id> --thinking <level>`, the Herdr launch flags (workflow model and thinking, depth, the role prompt snapshot reference) and `--herdr-workflow-recovery`. For a new interactive chat, an installed login launcher prefixes the command; on an older Core, a shell-hosted chat still uses the original shell wrapper.
- `folder` is the session's working folder, so a teleport moves it together with the session file.
- `env` holds only the launch variables listed in `recovery-record.mjs` (`PI_CODING_AGENT_DIR`, `PI_OFFLINE`, `PI_SKIP_VERSION_CHECK`, `PI_TELEMETRY`, `HERDR_APP_BIN`, `HERDR_WINDOWS_POWERSHELL`, `HERDR_PLANNOTATOR_MODE`, `HERDR_HEADLESS`) that are set in the Pi's own environment. Per-process and secret values never go in: the pane runtime's markers, the Plannotator socket, token and session, and any name that looks like a credential. A test checks the record against that deny list, and the App's copy of the list in `src/pi_install.rs` against this one.
- The record is sent when the session starts, before the first model call, and again when the session file, the folder, the model, the thinking level or the profile changes. Changes are debounced by 300 ms and compare-and-set on the record's revision. A core that cannot be reached is retried with the core's own backoff (1.5 s doubling to 60 s), with one warning when it keeps failing. A state the core already holds is not sent again, so a turn's end costs no call.
- The core keeps the record through any number of losses and retries a failed relaunch with backoff, so nothing re-arms it after a recovery. The App also sends the launch command (without the task) as the record in `terminal.run`, so the record exists before the Pi has started.
- A recovered Pi (`--herdr-workflow-recovery`) continues an interrupted turn once and otherwise waits. The flag is added by the Core's recovery command, including for the GUI v2 broker's Pi child, not for reloads, session switches or a fresh GUI v2 pane. The session branch tells whether a prompt, tool result or tool call was left unanswered. A graceful Pi signal or loss of the GUI v2 broker's input can also leave an abort: the extension attaches the stop source to the saved message, so only a shutdown abort continues. A deliberate stop, an older abort with no source, a finished answer or a provider error is not replayed. A proven shutdown can continue a saved first turn; an ambiguous first turn keeps the startup warning. Recovery sends a continuation prompt rather than resending the launch task, and Pi's own provider retry still applies.
- Only the core relaunches. The extension never starts a Pi for a terminal; a Pi reopened by the pane runtime after GUI v2 keeps the runtime's record while its session is unchanged.

**Without it** the Pi sets the old one-shot `recover` argv (`terminal.keep` with `recover`, a herdr-core fork feature) as before: `node <pi cli> --session <session file>` plus its Herdr launch flags, set on session start and refreshed after each turn, run once by the core after a loss. The resumed Pi waits for the user: nothing is sent to it.

The command follows the session the Pi shows, so `/new`, `/resume` and forks move it, and a Pi started from a shell sets it once the core sees it in the foreground. A deliberate quit (`/quit`, Ctrl+D) forgets it, or lets Core consume it when it starts the armed shell, so a closed Pi stays closed; a reload, a session switch and a SIGTERM or SIGHUP from a shutdown or a closed terminal keep it. A nested Pi, a terminal the App does not keep and a Pi outside Herdr leave it alone. A core without either feature leaves terminals as plain shells after a loss, and the Pi shows one warning.

The App also gives every agent and helper it starts a terminal `name` (a-z, 0-9, `-`, `_`, `.`; a taken name gets `-2`, `-3`, and at last none), so a recovered agent keeps the name its parent and the user know it by.

## Sleep and wake

A Pi in its own kept terminal holds sleep during a turn and while extensions report unfinished background work, including open questions and followed helpers. The hold is released when the work finishes. This protection also runs when Workflow is off; it requires a core with sleep support.

Sending a Herdr message to a sleeping Pi wakes the terminal, waits for the same session and its new message socket, then submits the message. Wake or startup failures are returned to the sender without submitting it. If delivery cannot be confirmed, inspect the agent before resending. The resumed Pi must have an integration that supports the delivery deadline; update it before retrying if the App reports that it is too old.

## Placement

An `agent` opens in a new space of its own, named after the agent, with one tab of the same name. Replicas and sub-agents can instead open without a pane when helper placement is set to popup; a sub-agent with `askUser: true` remains in a space unless its caller is headless. For `agent` and `subagent`, the launch is on the requested `machine`, else on the calling Pi's machine. A replica starts on the calling Pi's machine. Each starts in the given folder without taking focus. The tool has no way to put an agent into an existing space. Apps opened for an agent in a space (Linear, GitHub, Files, Diff, reviews) open as tabs there. `agent.remove`, from the user or from `delete(herdr:<terminal>)`, closes the agent; its space closes with its last tab.

## Identity and transport

Only the terminal's own Pi publishes `herdr.pi`. Its version-1 label contains `pid`, `session`, the available model catalog (`models` with `id` and `name`), and `startup`. The catalog uses the scoped picker models when present, otherwise the authenticated model registry. Refresh happens on session load, model selection and before a run.

The App accepts a catalog only while the terminal is live and the label PID matches the terminal's root Pi process or its verified foreground process. Root identity also works before the core's first foreground sample and while Pi runs a child tool. Agent mutations also require the inspected PID and session. The requesting Pi's prompt includes its PID and exact App terminal, machine and space IDs after verifying its placement. A nested Pi cannot claim an inherited terminal. Such a Pi, for example one started by another Pi's tool behind a wrapper shell, stays inactive without warnings: it publishes no label, gets no Herdr prompt section, and its Herdr tools report that agent context is unavailable.

Local `hc` verifies and labels the requesting terminal. The App publishes a private `herdr.app` route before launch. Requests travel back to that originating App through a bounded, versioned core document and a small label trigger, not an executable on the Pi machine. This works over the App's existing local/SSH connections, including machines unknown to the calling Pi's core. Requests are claimed with compare-and-set before dispatch; accepted or uncertain mutations are never replayed. App restarts change the route epoch. Missing routes require updating the App and reloading Pi.

Requests from one calling terminal run in submission order. Each terminal has its own App worker, so one caller's long request or burst does not block other callers. There is no request-count limit. If pending data occupies the Core document's byte budget, admission waits for space within the request's original deadline. A payload that could never fit is refused with instructions to shorten it.

The same deadline covers waiting, dispatch and response. Once the deadline passes, the caller can withdraw a still-unclaimed request only by a confirmed compare-and-set. If App may already have dispatched it, inspect Herdr before retrying. After reading a completed response, the caller removes only its own record. Acknowledgement never replays the operation.

Messages use the target Pi's authenticated local socket and `pi.sendUserMessage(message, { deliverAs: 'steer' })`, reached through `machine.exec`. A working Pi receives them after its current tools and before its next model request; an idle Pi starts a turn immediately. They never type into terminal input: an exited or replaced Pi cannot turn a task message into a shell command. Socket credentials stay private in core labels and never enter tool results or the prompt.

## Inspection

Omit `screen` on `agent.inspect` to read a timeline from the active Pi session branch. It starts at the last assistant text part and includes subsequent reasoning and calls in time order. Up to five calls and three reasoning parts are retained; omitted counts are explicit. Calls report running, failed or done state, without results. A pending user question includes its options. Busy state and errors retain their lifecycle semantics. An aborted turn has `aborted: true`; `abortSource` is `shutdown` or `user` when recorded, and is omitted for older or unattributed aborts. No model or Usage extension is involved.

The sleeping snapshot exposes `slept_at`, `wake_error`, and `wake_attempt_id` when the core provides them. The ID is opaque and identifies one wake attempt, even if a later attempt fails for the same reason. An older core may omit it; in that case the App returns `null`. This does not change `agent.send` receipts.

Replies preserve newlines and both ends when cut (12,000 characters maximum). Reasoning is bounded to 600 characters, call summaries to 160, and the serialized timeline to 48 KB. The App verifies the same PID/session after reading. A sleeping Pi returns its retained identity and a sleeping snapshot without a timeline; read again after it wakes for its session history. An unavailable or old Pi returns an error naming the reason; there is no automatic screen fallback.

`agent.history {terminal, query?, caseSensitive?, before?, limit?}` reads the whole active branch, including user messages and tool results. Each item has a stable zero-based index and timestamp. Paging returns up to 20 items by default, at most 50, before an exclusive index. Text is cut to 4,000 characters with a marker. Literal queries of at most 200 characters return newest matches first with context snippets; matching is case-insensitive unless requested otherwise. Responses stay within 120 KB.

Set `screen: true` for the unmodified terminal screen and optional history (`lines`: 0–400; command default 80). Set `screen: false` for identity/status metadata only. These explicit modes remain available to the CLI and startup observation.

`agent.rename {terminal, pid, session, name}` uses this route to change the name in the exact running Pi session. Pi writes the name through its session API and confirms the result. It refuses stale identities, sleeping or unreachable Pis, and sessions Pi has not saved yet. A new session becomes renameable once Pi saves its first exchange. The rename sends no user message, keystroke or wake request. An unconfirmed rename should be checked in Pi before retrying.

`agent.descendants {terminal?}` lists the agents below a terminal by their recorded owner (sub-agents, replicas and tamed helpers, at any depth) in one read-only call. The reply is `{target, descendants}`. `target` carries `terminal`, `name`, `state`, `status`, `exited`, `pid`, `session`, its own `owner` (`{terminal, session}` or `null`) and `orphan`. Each descendant carries `terminal`, `name`, `parent`, `depth` (1 is a direct child), `relation` (`subagent`, `replica`, `tamed` or `unclassified`), `state` (`live`, `asleep`, `waking` or `finished`), `status`, `exited`, `orphan`, `pid` and `session`. `orphan` is true when the recorded owner's terminal is finished or gone, or its Pi exited; a sleeping owner is alive. Without `terminal` the reply is a flat `{descendants}` of every owned agent with `depth: null`. Ownership is never changed by the read, and a child whose owner record cannot be read yet falls back to its launch owner.

## Parked helpers

Parking needs a Core that advertises `recovery_record` (herdr-core fork 38 or newer). On older Cores it refuses without closing the helper.

`agent.park {terminal, pid, session, revision}` closes the calling Pi's own idle sub-agent or replica for good and keeps a bookmark of it in the owner's document `hp.<sha256(owner session)[..28]>` on the App's local Core. The bookmark holds the name, relation, launch assignment (first 1024 characters), Pi session id and file, folder, machine, model, thinking level, depth, and the recorded launch command and recovery environment (credential-named variables are dropped). The owner is the caller named by the mailbox claim and the recorded owner at the given `revision`; its pid and session never come from the arguments. The App refuses without closing anything, replying with a `HERDR_PARK_*` code, `effect: not-applied` and the blocking items in `data`, when:

- the caller is not the recorded owner at that revision (`NOT_OWNER`), the agent is tamed or user-started (`NOT_HELPER`), or its identity changed or its Pi is gone (`STALE`);
- its tab holds other panes (`SPLIT_TAB`), or any descendant is not `finished` (`DESCENDANTS`);
- it is working: a turn runs, the Core `hold` is set, `agent.inspect` shows busy, a pending question or pending items other than a non-waking bound task, or the snapshot is unreadable (`WORKING`, with `reason` and `items`);
- its command is not a direct Pi launch with an existing absolute `--session` file (`NOT_REOPENABLE`), or the owner's document holds 32 items (`FULL`).

Park writes the item as `closing`, closes the agent, then commits `parked`. A crash between the steps is settled by reconciliation at App start and on every `agent.parked` read and restore: a `closing` item whose terminal is still live is dropped, one whose terminal is gone is promoted. A repeated park for the same terminal and session returns the existing bookmark.

`agent.restore {id, requestId, message?}` starts a new Pi from the bookmark's recorded command in a new unfocused space named after the agent, owned by the caller with the bookmark's relation. The optional message is the first task, tagged with the sender. The item moves `parked` → `restoring` → deleted once the new terminal publishes a Pi label with the same session id; a failed launch returns it to `parked`. A retry with the same `requestId` never launches a duplicate: it returns the recorded launch while the entry is available. If the first request has not recorded a terminal yet or another request is in flight, it returns `BUSY`. Restore is refused, and the bookmark stays, when a live, asleep or waking terminal already runs the session (`SESSION_OPEN`), the machine is disconnected, or the folder or session file is gone (`UNAVAILABLE`); an unknown id, or one of another owner, is `UNKNOWN`. `agent.parked {owner?}` lists the caller's bookmarks without their recovery command; `agent.parked.forget {id}` deletes one. The user, through `herdr-app do`, lists every owner's bookmarks, restores any of them as a user-owned agent (the item then reads `restored-by-user` for its owner) and forgets them.

Through the bridge, a refusal reaches the caller as `HERDR_NOT_SUBMITTED` with `reason: "refused"` and `refusal: {code, data}`. Park and restore are tracked like `agent.remove`; `agent.restore` waits up to 100 s.

`agent.remove` also ends a live terminal whose Pi exited and left a shell, for the caller that names the ended Pi's PID and session. Only that exited identity is accepted; a terminal with a running Pi still needs its current identity.

When the core confirms a Pi exit, `agent.inspect` may return `exit` with `kind: "user" | "agent" | "code" | "signal"`. A close includes the time (`at` in Unix milliseconds) and, for mailbox deletes, the closing agent's terminal and session. A natural exit includes `code` or `signal`. The default inspection no longer queries a dead Pi for a snapshot when the exit cause is known. A successful `agent.remove` also returns this metadata when available. Older or unattributed records may omit it.

## Resource bridge

The `pi-agent-herdr` IDE extension uses the synchronous `herdr:bridge` event. Its request supplies a `provide(api)` callback; an active integration provides `{version: 1, command(name, args)}` during emit. The bridge accepts only `agent.list`, `agent.inspect`, `agent.descendants`, `agent.history`, `agent.send`, `agent.remove`, `agent.park`, `agent.restore`, `agent.parked`, `agent.parked.forget`, `agent.replicate`, `agent.subagent`, `agent.ownership`, `agent.helper-locate`, `machine.list` and `workflow.get`, using the same authenticated AppClient and origin checks. The App refuses `agent.send` and `agent.remove` for the calling Pi's own terminal, and `agent.remove` for a tab with other panes. It provides nothing outside an owned Herdr terminal. Reload Pi after updating the integration.

`origin()` returns the caller's App-bound terminal and space. It rechecks terminal ownership and resolves the exact address in the initiating App.

`commandTracked(name, args, {toolCallId?})` returns `{id, revision, result}` after recording a session-scoped result. It saves a write-ahead journal before execution and a separate durable Core receipt for each consequential App request. A composite call that stops partway is `unknown`; recovery reports its available individual receipts without replaying any action. `HERDR_NOT_SUBMITTED` has `effect: not-applied` only when no mutation in the tracked call was submitted. Its `reason` distinguishes `queue`, `busy`, `app-version` and `storage` refusals; `HERDR_OUTCOME_UNKNOWN` has `effect: unknown` and `requestId`.

For a direct `agent.send`, a confirmed failure before submission returns `HERDR_WAKE_FAILED` with `effect: message-not-sent`, the wake error, request ID and recovery revision. This confirms only that the message was not sent: wake itself may have changed the terminal state, so inspect it before retrying. An unconfirmed receipt or a partially completed composite call remains `HERDR_OUTCOME_UNKNOWN`.

A receipt validation refusal is recorded as not applied when the caller observes it. The refused receipt is left untouched because its identity could belong to another request. If the caller stops before recording the refusal, its outcome remains unknown; recovery cannot safely infer non-dispatch from a missing or invalid receipt.

When Core recovers a workflow Pi before its first successful response, Pi explicitly selects the workflow model and thinking. If the recovered session has no successful response and no recorded shutdown abort, the App reports interrupted startup. Recovery never replays the original task or starts a fallback for an ambiguous interruption.

`recovery.list()` returns this session's unacknowledged `{id, session, operation, toolCallId, state, revision, recoverable, result?, error?, evidence?}` entries. `revision` is a stable SHA-256 hex string over the event; an arriving late receipt creates a new revision. `pending` means the caller is still running or its process may still be alive. `error` is a final refusal whose structured effect is `not-applied` or `message-not-sent`; it is not a successful result. An inactive event is `recoverable` even when the call returned in this process. The IDE checks saved tool-result markers before delivering it again. `recovery.ack({items:[{id, revision}]})` acknowledges exactly those events, only after their delivery is recorded in the Pi session. Acknowledging `unknown` keeps any pending receipts so that late results remain visible under another revision. Once all receipts are final, acknowledging the current unknown event releases its group and schedules receipt cleanup. A session switch preserves the old session's entries and exposes only the new session's entries. Internal background reads use `command`, not `commandTracked`. Up to 256 groups may remain unconfirmed in a session; once full, recording a new group fails before dispatch rather than deleting unread entries.

The local journal uses Node's built-in SQLite and atomic transactions. A per-request SQLite lock keeps a running request `pending` and is released when its owning process exits. Entries created by older versions lack this lock and use a conservative PID check, so PID reuse can delay their recovery. A direct interrupted request can recover its completed App result; a partially completed composite request remains `unknown` and includes any available receipts as `evidence`. If App stops after the side effect but before it records the receipt, the effect remains unknown. Acknowledgement records Core receipt cleanup in the same transaction; `recovery.ack({items:[]})` retries any outstanding cleanup and returns `cleanupPending` for failures.

`agent.ownership {action, terminal, expected, revision?}` reads, claims or releases helper ownership. `expected` contains the target's inspected `pid` and `session`; sleeping and waking helpers retain that identity for ownership checks. In a GUI v2 pane the terminal's process is the broker, so the target counts as live when its label's `rpcOwner` is the terminal's pid and the labelled Pi is that broker's live child (Linux, checked in `/proc`); the same rule admits a GUI v2 helper's handoff. For a finished helper, a read may omit it and use the retained Pi identity or initial launch owner. The caller's own identity comes from the verified bridge context. Initial ownership is attached to the helper's first published Pi session. A target-core compare-and-set document records claims and releases, and an explicit release remains free even though the initial launch label remains. A replacement Pi session starts free; a claim replaces the old session's document using its revision. `release` requires the observed revision. An uncertain write requires inspection before retrying. A recorded owner that is provably gone, because its terminal no longer exists or finished or its Pi exited and left the terminal to another process, no longer blocks a `claim` and no longer restricts `release`: any caller may take over or release its helpers, still under the revision check. A sleeping or waking owner is alive, and an owner that cannot be read, is still starting or has a replaced session counts as alive.

Ownership transfers use a separate authenticated Pi IPC operation; they never send user messages or terminal input. The managed integration advertises `ownershipEvents: 1` on `herdr.pi` only when the IDE extension responds synchronously to `herdr:ownership-event` with `provide({ version: 1, receive })`. The App probes that route before a live transfer. Root drops also require `root: 1` from that receiver, published as `ownershipRoot: 1`, because the moved and loss events carry `newOwner: null`. Those events cannot wake a Pi. A receiver without root support can still take part in an ordinary transfer. Each delivery verifies the addressed PID and session, the current terminal holder and the deadline before handing the event to the IDE receiver. Events can be delivered while Pi waits for a user answer; Pi queues events that steer a running turn until it can process them. A queued reply does not confirm that an event was saved to the session. For transfer context only, the App uses a recorded launch task bound to the first Pi session, or requests a bounded excerpt of the initial user assignment. Neither field appears in ordinary inspection.

A Hierarchy drop can change the owner between machines registered in the same App. The compare-and-set runs only on the helper's root Core, using the App's exact addresses for both sessions. The coordinator checks the new owner's entire ownership chain before writing. If a link cannot be read, it refuses the drop. Each notice runs on its recipient's machine; a committed edge stays in place if a recipient goes offline, and pending delivery can resume when that exact session returns.

The IDE's private bridge method `ownershipReport({ id, target, revision, report })` submits watcher reports to the App, which checks current ownership before delivery. The managed integration adds the verified caller's PID and session. A valid App route without `ownershipReports` for its current route epoch returns `{ state: "unsupported" }` without submitting a mailbox request. A refusal or unknown effect from a current App does not permit direct delivery as a fallback.

On a Teleport between cores visible to the same App, ownership stays on the original core. The source Pi prepares a transfer, and the committed arrival presents a private proof and changes only the active address. The owner revision changes on claim or release, not on relocation. `agent.helper-locate {terminal, session}` returns `{terminal, root, revision}` for the caller's own matching helper, or null when no routed ownership is visible. The original address remains a lookup key after its terminal closes. A copied transcript, a public arrival label or an unrelated Pi session is not an ownership proof.

Helper launches record `herdr.relation` as `subagent` or `replica` and the initial owner in `herdr.helper-owner`. Launch labels do not track later claims or releases. Ownership documents written by a claim include `relation: "tamed"` alongside the owner; a release writes both as null. Consumers must read the ownership document before treating a launch label as current.

`agent.replicate {name, session, folder, model, thinking?, task}` starts a replica of the calling Pi: `pi --session <session> --model <model> [--thinking <thinking>]` with `task` as its first message, on the caller's machine. The bridge checks the input (absolute folder, absolute `.jsonl` session, known thinking level) and launches only Pi, never another argv. It returns `{terminal, tab, space}` for a pane, or `{terminal}` for a paneless helper. `pi-agent-herdr` writes the session copy before the call and follows the replica afterwards.

`agent.subagent {requestId, name, folder, profile, task, machine?, askUser?, guest?, model?, thinking?, fallbackModel?}` starts a fresh Pi as a workflow-profile launch, with placement as described above. The optional overrides select a target machine and model settings. It returns the same launch receipt once the sub-agent answered for the first time or startup ended; an unknown profile refuses with the current profile IDs. A primary launch explicitly confirmed as not submitted may be retried with the same request ID. This includes older receipts containing an exact mailbox admission refusal with no prior launch attempt. An unknown effect or a failed fallback retains the receipt and is never automatically relaunched. `workflow.get` returns the profiles for `herdr:profiles`.

Replicas and sub-agents carry `--herdr-depth <n>`, one more than their caller (an agent the user started is depth 0). Replicas and sub-agents can launch their own replicas and sub-agents at any depth.
A replica is always a guest. Pi requests a guest sub-agent with `agent.subagent`'s optional `guest: true` when its folder overlaps the caller's; Herdr does not compute folder overlap. Guest launches carry the boolean `--herdr-guest` and expose `HERDR_GUEST=1` to the Pi process. The mark is fixed at launch and preserved across resume, recovery, park/restore and pane handoff; taming does not change it. No terminal label is used.

Read `herdr:<terminal>` before writing to or deleting it. The resource extension keeps the observed identity privately and refuses writes after a replacement Pi or during startup. Messages are not entered into the dialog. Pi queues messages while a tool is waiting for the user, but an idle Pi can start a new turn even if a dialog is open. Use `herdr:<terminal>/history` for paging and literal search over the full branch. Repeated timeline reads omit an unchanged reply. See `docs:herdr` in Pi for resource addresses and read budgets.

Codemode timeline entries show the tool name; their scripts remain available in history. A non-blocking background question appears in `pending` without normally marking the agent as waiting. Foreground questions and dialogs appear as `waiting` on a best-effort basis: Pi merges overlapping prompt events, and a restored question may not have a live tool call, so these display states can be ambiguous. They do not gate message or ownership-event delivery. Untitled foreground dialogs show a reminder to answer in Pi.

The real-Pi form delivery integration test requires a separate pi-agent-ask checkout. From this directory, run `HERDR_ASK_EXTENSION=/absolute/path/to/pi-agent-ask/src/index.ts node --test test/ask-message-real-pi.integration.mjs`. It is not part of the default test glob; the RPC cases require Linux.

A timeline includes `pending` and `pendingOmitted`: the current extension-reported work and the number omitted to fit the snapshot. On each read, the integration emits the synchronous `agent:pending-work` event with `{ version: 1, add }`. Extensions subscribe and call `add({ kind, summary, state, wakes, startedAt })` for each relevant item. `kind`, `summary` and `state` are strings, `wakes` is true if it can wake the agent, false if it cannot, or null if that depends on a later decision, and `startedAt` is a Unix timestamp in milliseconds. A publisher may provide `wakeOn` as a short description of the event that wakes the agent. A finished item may also provide `endedAt` in the same units. Publishers own the lifecycle and report current facts, including recently finished work they retain; the collector holds no registry between reads. Items that wake the agent come first, then newer items. The list is capped at 40 and further bounded by the timeline transport budget.

Items that the replacement Pi restores from the same saved session may set `paneHandoff: 'restore-from-session'`, as the helper-following publisher does. Other unfinished items block TUI ↔ GUI v2. The opt-in affects only pane handoff and is not part of the timeline. Unfinished work holds sleep even if resumable, except a bound task (`kind: 'task'`, `wakes: false`): its binding remains visible and follows the saved session, but cannot wake the agent.

For opt-in Linux handoffs, the IPC wait samples only the target Pi's PID and process-start identity. Its CPU time and `/proc/<pid>/io` character read/write counters (including stdout writes) refresh a 10-second startup idle interval, with no total duration cap. Pi's synchronous initialization has no progress events, so these are startup liveness proxies, not proof of useful work. This supervisor ends with the Pi IPC request; it must not be used as history-transfer progress. Identity loss, process exit, unavailable sampling, and startup stall are reported distinctly without exposing the socket or token. Older peers and Windows retain their existing fixed idle timeout.
On older Cores without streaming exec support, the liveness-enabled handoff falls back to bounded exec with a 600-second total ceiling.

## Headless helpers

A headless agent cannot reach the user. `askUser: false` on `agent.subagent` asks for one; a missing field or `true` leaves the helper visible, so an older caller keeps working. The App decides at launch, from the launching terminal's own `herdr.headless` label and not from the caller: a helper (sub-agent or replica) launched by a headless terminal is headless whatever `askUser` says, and a restore of a parked helper keeps its mark and takes its restorer's. A headless launch sets the Core label `herdr.headless = "true"` on the helper's terminal and `HERDR_HEADLESS=1` in its Pi's environment. The variable is part of the recovery record's environment (`LAUNCH_ENV`), so a Pi that Core reopens after a restart, sleep or loss keeps it, and the park bookmark records the mark. The Pi starts as a TUI until it is launched as an RPC server (LPT-2659).

The extension gates the Pi when `HERDR_HEADLESS=1`, or when its terminal carries the label (for a Pi restarted without the variable): `agent`, `ask_user`, `wait_for_answers`, `show_to_user`, `show_diff_to_user`, every tool named `plannotator*` (the Plannotator tool, its Inbox tool and the plan tools) and the MCP tools of a plannotator server leave the active set at session start, before each prompt and each turn, so they are not declared to the model, not callable from Codemode and not found by `tool_search`; a direct call is refused. Nothing else changes: `write` to `herdr:` addresses, including a helper's message to its owner, stays. Without the mark nothing changes.

## Workflow models

`workflow.models` reads the selected machine's installed Pi SDK and global `enabledModels` settings without starting Pi or loading its extensions. Scope patterns use Pi's resolver against its local model catalog, including `models.json` and models without credentials. With no scope configured, it lists the local catalog. A current live Pi can supplement it with extension-defined models. Project-specific scopes and providers loaded only by extensions need a live session or manual entry.

The App caches snapshots for 30 seconds and refreshes them off the UI thread. The reply includes `loading`, scope diagnostics and lookup errors. Looking up a catalog does not refresh credentials or fetch network model metadata. A catalog error leaves both pickers available: enter an exact `provider/model` in their search to select it. Every thinking level can be saved for any model; availability is checked at launch.

## Startup and receipts

Workflow launches pass `--herdr-workflow-model` and `--herdr-workflow-thinking` alongside Pi's normal model and thinking flags. The extension checks the actual selection before the first request. A substituted model or clamped thinking level publishes a startup failure and blocks that request. The startup fallback applies once, with the same requested thinking level. Launch receipts keep each attempt's model, thinking level, outcome and error, including the primary error after a successful fallback. An early Pi exit includes its retained terminal error.

A successful assistant response, including a tool call, permanently changes startup to `started`. Reload preserves that boundary. A first-response error changes startup to `failed` only after Pi settles, allowing Pi's own automatic retries first. Later model errors never reopen startup fallback.

Create saves a write-ahead receipt under the Pi agent directory's `herdr-orchestration/requests`. Reuse a task's stable `requestId` and identical inputs after interruption. A repeated request returns its saved receipt without launching again. Concurrent callers cannot claim the same receipt. An unconfirmed launch is `unknown`; inspect Herdr before taking further action. Do not change the request key to retry it.

Create observes startup for up to 90 seconds. Only a verified first-response failure or early exit permits one configured fallback attempt. A blocked, cancelled, disconnected or timed-out observation leaves the existing agent intact and reports its state. The primary is rechecked before fallback. A recovered primary is not replaced. A fallback with a pane joins a live primary's space when it has one; after an early exit or a paneless primary it opens a new space. A popup helper fallback has no tab or space, regardless of the primary's placement. A failed primary stays available for inspection rather than being removed automatically: the user may resume it while fallback starts. Leave removal to the user in the App's UI or CLI.

Open **Settings → Workflow** to add, edit or remove a role. **Save role** commits the name, description, models, thinking and optional system prompt together. With **None**, Pi uses its normal system prompt and the role retains the saved text without sending it. **Append** adds the role text without removing existing instructions. **Replace** replaces Pi’s base instructions; project instructions, skills, Herdr context and tools remain available. Append and Replace require nonblank text.

A change affects only new sessions. The primary and any startup fallback use the same saved prompt, and the session retains it across reload, same-machine pane handoff and recovery. Moving a session to a different machine does not copy its snapshot. The App stores active snapshots in `herdr-workflow-prompts/` inside the target's Pi agent directory (normally `~/.pi/agent/`, in the user's profile on Windows). The snapshot files are retained indefinitely so old sessions can resume. Remove a snapshot manually only when none of its sessions need to resume; an unreadable snapshot prevents Pi from sending a request. The editor is not a secret store: Pi or the provider can record the model context.

`workflow.get` and `herdr:profiles` list role metadata only. A launch uses the selected profile unless explicit model or thinking overrides are supplied. An unknown profile is refused with the current profile IDs.

### Agent launch from GUI v2

The managed RPC Pi can start independent agents and helpers with the same Workflow profiles as TUI Pi. Its saved session and live broker must match the current pane route. Core verifies the requesting Pi's process instance on that terminal, and the App checks it again before dispatching a launch. A stale connection cannot start an agent. The helper keeps the initiating terminal and saved session as its owner when the pane changes modes.

## Checks

```sh
npm ci --prefix integrations/orchestration
npm run check --prefix integrations/orchestration
npm test --prefix integrations/orchestration
```

The suite covers request receipts, fallback boundaries and identity guards, plus real-Pi deferred registration, native tool error rendering and module refresh on reload. Run integration checks on the build worker. Verify the installed App and reloaded Pi when changing the runtime contract.

### Live fixture setup

Use a separate App executable, App home, Core session and scratch Pi profile. Use a private Core config directory (`XDG_CONFIG_HOME`) and leave `HC_SOCKET` unset so the fixture uses its own session endpoint. On the Windows worker, set these values in the interactive launch script, not just in the SSH or WSL shell that schedules it. Use a one-off Interactive scheduled task with `-RunLevel Limited`.

Before starting the App or any fixture Pi, set `HERDR_APP_HOME`, `HC_SESSION` (a dedicated `test-*` session) and `PI_CODING_AGENT_DIR` (an absolute scratch path) in that launch environment. Start the test Core explicitly with `hc server start`. Then run the preflight from this directory:

```powershell
& $hc server start
if ($LASTEXITCODE -ne 0) { throw 'Fixture Core did not start' }
& node test/live-preflight.mjs fixture.json
if ($LASTEXITCODE -ne 0) { throw 'Do not start the fixture App or Pi' }
```

Set `$hc` to the absolute path of your test `hc.exe`. The JSON must include `hc`, `appHome`, `coreSession` and `piAgentDir` with the same executable, App home, Core session and scratch directory. Keep the path spelling identical in `piAgentDir` and `PI_CODING_AGENT_DIR`; `hc`, `appHome` and `piAgentDir` must be absolute. Use the same Core config and session to start the App. The live runners (`test/live-app.mjs`, `test/live-inspect.mjs` and `test/live-sleep.mjs`) use these fields and check them again before issuing App commands.

The preflight checks that the machine registry is empty and that a local `machine.exec` (`hc exec`, no `--env`) sees the exact scratch path. An empty registry does not prove that the local Core has the scratch environment: the App can write its managed extension on connect, before launching Pi. If the variable is missing or different, stop **only** the test Core with `hc server stop`, set the scratch variable in the launch environment, explicitly start the test Core again, and rerun the preflight.

After it passes, copy `test/fixtures/live-provider.ts` into the isolated test project's `.pi/extensions/` to verify without paid inference. It registers `herdr-fixture/{controller,success,primary-error,fallback-error,late-error,slow}`. Load `pi-agent-ide` and `pi-agent-herdr` for resource checks. The controller's first user message is JSON `{ "name": "read", "arguments": { "path": "herdr:" } }`; it calls the actual shared resource tool and prints its result. Never install the fixture in personal extension settings. Remove the test App, its own core holder and project after verification.

To exercise role prompts through the real App, run
`node test/live-workflow-prompts.mjs <fixture.json> <absolute path to pi-ai/dist/index.js>`.
Use a fresh fixture: this check seeds its Workflow profile repeatedly and kills one fixture Pi on Linux to test recovery.
In addition to the preflight fields, supply `home` (the runner's scratch home), `exe` (the App), `folder` (the fixture project), `trace` (the path in `HERDR_FIXTURE_LOG`) and `results` (the report path).
Trust only the fixture project in the scratch Pi profile. Give its `AGENTS.md` the marker `WORKFLOW_FIXTURE_PROJECT_INSTRUCTIONS`, and put `WORKFLOW_FIXTURE_BASE_INSTRUCTIONS` and `WORKFLOW_FIXTURE_DISCOVERED_ADDENDUM` in the scratch agent directory's `SYSTEM.md` and `APPEND_SYSTEM.md`. Add a valid fixture skill with `WORKFLOW_FIXTURE_SKILL` in its description. The script starts its own controller.

### Workflow UI regression check

Use an isolated App with scoped models configured and no running Pi:

1. Open Settings → Workflow. Confirm the role list keeps file order and shows names and descriptions. Open a role; Back returns to the list. Confirm `workflow.open` opens the same Settings tab without changing the right side panel.
2. Select a machine and open a primary model picker. Confirm model names and IDs are visible. Scroll through the picker independently of the Settings page.
3. Confirm the scoped models appear in both pickers. Search by name or ID, then enter an uncatalogued `provider/model` and select it. Repeat manual selection with the catalog unavailable.
4. Set one of the six thinking levels and a fallback model, or select No fallback. Confirm `workflow.get` shows the previous selections until Save role, then reopen the role and check the new selections.
5. Edit a role's name and description. Add and remove a role; confirm that existing role IDs and order are unchanged. Check each change with `workflow.get`.
6. Make the isolated role file temporarily unwritable. Confirm a failed save reports an error and keeps all edits in the editor, then retry after restoring writes.
7. Turn Workflow off in Integrations. Confirm Settings → Workflow shows a notice and the editor still opens and saves.

These checks exercise native layout and input; catalog and model-filter tests do not replace them.
