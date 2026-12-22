# Host app behavior Astrolabe relies on

Astrolabe runs inside agent apps it doesn't control. This page records what those apps do at the points the program depends on, where each fact comes from, and what hasn't been checked. Cite it instead of assuming; recheck a fact when the app's version moves.

Checked on 2026-11-09 with Claude Code 2.1.316 and Codex CLI 0.166.0 on macOS. "Docs" means the app's published reference on that date. "Probe" means the behavior was run in a disposable config folder and observed.

## A hook that times out or fails

**Claude Code** (docs). A `PreToolUse` command hook that times out, crashes, fails to start or prints invalid JSON does not block the tool call: the call continues through the normal permission flow. Exit code 2, or a deny decision on exit 0, blocks. Setting `"onFailure": "block"` on a command hook makes a failed or timed-out hook block instead; it needs 2.1.295 or later. Plugin hooks are documented as the same shape as settings hooks, with no stated restriction on `onFailure` or `timeout`. Sources: [hooks reference](https://code.claude.com/docs/en/hooks), [plugin manifest reference](https://code.claude.com/docs/en/plugins/manifest-reference).

Command hooks default to a 600-second timeout. `UserPromptSubmit` defaults to 30 seconds, and `SessionEnd` hooks share 1.5 seconds unless a longer per-hook timeout is set.

**Codex** (docs and probe). Hooks default to 600 seconds; `SessionEnd` and `Interrupt` default to 1 second and allow at most 3. Exit code 2 or a deny decision blocks. The docs do not say what happens when a local command hook times out or fails. Source: [hooks](https://learn.chatgpt.com/docs/hooks).

Probed with a trusted `PreToolUse` command hook that had a 10-second timeout, in an unattended `codex exec` run:

- a hook that exits 2 at once blocks the command
- a hook that exits 1 lets the command run
- a hook that exits 0 after printing invalid JSON lets the command run
- a hook that sleeps 25 seconds and then exits 2 lets the command run; the run took about 26 seconds, so the command waited for the hook and its late denial was ignored

Not checked: `onFailure` set from a plugin's `hooks.json` in a live Claude Code session, and whether Codex has a setting that makes a failed hook block.

So in both apps a guard hook that runs out of time or fails lets the command through. The guard has to finish inside its own timeout, and nothing else stands behind it.

Astrolabe's hook answers inside that timeout once it's running, and denies when it fails partway. What's left is a program that's missing or dies as it starts: it gives no answer, so the command runs. A hook that is still writing the notes when its answer is due answers, waits for that git until just inside the timeout, and exits; a git still running then finishes without the hook, which is the same exposure as when the app ends a hook. `onFailure` is not set in the plugin's manifest, because with no matcher it would block every tool call in every session on a machine where the program is missing, and it is unprobed from a plugin.

## What the agent sees of a command that fails

The hook hands back a read of an effort command's reply in place of the command. In a POSIX shell, a refused or failed command's read is `cat '<reply>'; false`, so the shell's status matches the reply. In PowerShell the read stays a plain `Get-Content`, which succeeds whatever the reply says.

**Claude Code** (probe, Mac, 2.1.316, 2026-11-18). One-line `claude -p` runs on a small model, each running a given Bash command:
- `cat '<reply>'; false` in plan mode, auto mode and the ask-first mode (`manual`): it ran without approval each time, and came back as `Exit code 1` followed by the reply. `false` is on the read-only list.
- `cat '<reply>'; touch '<file>'` in the ask-first mode: denied as needing approval, which shows that mode applies the read-only check. Headless plan mode let that same `touch` run in the session's own folder, so plan mode alone wasn't a usable control.

**Claude Code, PowerShell** (read from the 2.1.316 and 2.1.325 binaries, not probed). `exit 1` isn't in the PowerShell tool's read-only cmdlet map, so `Get-Content …; exit 1` would fail the read-only check, and plan or auto mode could stop the read and hide the reply. PowerShell keeps the read that succeeds.

**Codex** (its own transcripts, Mac, 2026-11-18). A shell command's result carries `exit_code` beside its full `output`, as for a failed `kill` with exit code 1. No live probe was run. Its approval treatment of a failing read on Windows isn't known.

## How much hook text reaches the model

**Claude Code** (docs). A hook's `additionalContext`, `systemMessage` and plain output are capped at 10,000 characters, with no setting to raise it. Past the cap the text goes to a file and the model gets the path and a preview of up to 2,000 characters.

**Codex** (docs). Each hook output message is limited to roughly 2,500 tokens by default. `additionalContextLimit` on the command handler sets another limit in approximate tokens, or `0` for the full text. Past the limit the full text is saved under the temp folder and the model gets a head-and-tail preview with the path.

The two limits use different units, so one byte budget does not describe both.

## A compaction

**Claude Code** (docs). `SessionStart` runs after a compaction, automatic or `/compact`, with `source: "compact"`; the other sources are `startup`, `resume`, `clear` and `fork`. `PreCompact` and `PostCompact` exist too. The page doesn't say in so many words that a session-start hook's added context reaches the model after a compaction. Source: [hooks reference](https://code.claude.com/docs/en/hooks).

**Codex** (docs). After it compacts a root session, `SessionStart` hooks matching `source: "compact"` run before the next model request, and their added context reaches the continuation, mid-turn included. The sources are the same five. `PreCompact` and `PostCompact` exist too. Source: [hooks](https://learn.chatgpt.com/docs/hooks).

## What a hook receives for a shell command

Both apps document the command as the string `tool_input.command` and the session's working folder as top-level `cwd` (docs). Neither documents a command given as a list, a `cmd` field, or a working-folder field inside `tool_input`.

**Codex** (probe). A captured `PreToolUse` input for a shell command carried `tool_name` "Bash", `tool_input` holding only the string `command`, and top-level `session_id`, `turn_id`, `transcript_path`, `cwd`, `hook_event_name`, `model`, `permission_mode` and `tool_use_id`. When the model set the shell tool's own working folder, that folder arrived as the top-level `cwd`; `tool_input` still held only `command`.

Local evidence: of 226 denials in one Mac's guard log, the 214 that record a tool all came from a tool named `Bash` with a readable command. The `cmd`, `exec_command` and `workdir` shapes the tests model were not observed there or in the probe. The program still reads them: a command in `cmd` or given as a list, and a folder inside `tool_input` as the command's own, taken from `cwd` when it's relative. They are unobserved, cost little, and a guard that reads them denies safely.

Not checked: the PowerShell tool's input on Windows, and Codex's desktop app.

Codex states that the transcript format is not a stable interface for hooks.

## A session's scratch folder

The guard lets a recursive delete through inside a session's own scratch folder (`guard/scratch.rs`). What it relies on, checked 2026-11-18:

- **Claude Code** gives each session a folder named for its session id, the same id its hooks receive as `session_id`: `/private/tmp/claude-<uid>/<project>/<session id>/` on the Mac, holding `scratchpad/` and `tasks/`, and `%TEMP%\claude\<hash>\<session id>\scratchpad` on Windows. Subagents share the session id, so they share the folder.
- **Codex** names no temp folder for its session id: its folders in the Mac's temp folders carry random suffixes (`codex-artifact-session-…`, `com.openai.codex.…`), so the exception never matches it and its shared temp folder never qualifies. Windows isn't checked.
- On the Mac, `/private/tmp/claude-<uid>` is mode 700 and owned by the user; the shared `/tmp` isn't, so the folder's owner is checked against the owner of `$HOME`. On Windows `%TEMP%` is under the user's profile and is already the user's alone, so being inside it is the check. A delete there goes into a junction, so on Windows the whole path must already exist; on Unix `rm` without a trailing separator removes a link itself, so a last name the command makes first is safe.

## Registering a marketplace at a different ref

**Claude Code** (probe). With the marketplace `astrolabe` added at `#v0.5.0` and its plugin installed:

- adding the same source again prints "already on disk" and exits 0
- adding the same repository at `#main` fails with exit 1: the source doesn't match the entry in user settings
- the ref is stored in `extraKnownMarketplaces` in the config folder's `settings.json`

Per the docs, `plugin marketplace remove` without `--scope` removes the declaration from every scope; removing the last one uninstalls the marketplace's plugins and deletes their saved data where it can. `plugin marketplace update` and `plugin update` refresh within the configured ref. No documented command moves a marketplace to another ref in place. Source: [plugins CLI reference](https://code.claude.com/docs/en/plugins/cli-reference).

**Codex** (probe). With the marketplace added at `--ref v0.5.0` and its plugin added:

- adding the same source and ref again reports it is already added and exits 0
- adding the same repository with `--ref main` fails: the marketplace "is already added from a different source; remove it before adding this source"
- `plugin marketplace upgrade` refreshes to the latest revision of the configured ref
- after `plugin marketplace remove`, the `[plugins."astrolabe@astrolabe"]` entry was still in `config.toml`

So in both apps a ref change means remove, then add. A same-ref refresh never needs a removal.

### Replacing an installed copy at the same version

**Claude Code** (probe, 2.1.316). With the plugin installed and its cached copy made to differ from the marketplace's at the same version, and the install record's commit changed to an older one:

- `plugin update astrolabe@astrolabe` prints that it is already at the latest version, exits 0 and leaves the copy as it was
- `plugin install astrolabe@astrolabe` prints that it is already installed, exits 0 and leaves the copy as it was
- `plugin uninstall` then `plugin install` replaces the copy

**Codex** (probe, 0.166.0). `plugin add astrolabe@astrolabe` over an installed copy that differs replaces it and exits 0, with no removal first.

So a stale copy at the same version needs an uninstall first in Claude Code only.

### What a removal keeps

**Claude Code** (probe, 2.1.316).

- `plugin uninstall --keep-data` leaves the plugin's folder under `plugins/data/`, clears its `enabledPlugins` entry and keeps the marketplace; a later `plugin install` at user scope sets it enabled again
- `plugin marketplace remove astrolabe --scope user` with the plugin still installed also uninstalls the plugin and deletes its data folder
- the same removal after `plugin uninstall --keep-data` leaves the data folder in place
- removing a marketplace that isn't registered exits 1
- `plugin marketplace list --json` gives a Git source as `url` and `ref`, a GitHub shorthand as `repo`, and a folder as `path`
- a `file://` URL is refused as a marketplace source

**Codex** (probe, 0.166.0).

- `plugin marketplace remove` leaves the installed copy under `plugins/cache` as well as the `[plugins."astrolabe@astrolabe"]` entry with its `enabled` value; adding the marketplace at another ref and `plugin add` then works without `plugin remove`
- adding at a ref that doesn't exist fails with Git's checkout error and leaves no marketplace entry
- a folder source is recorded as `source_type = "local"` with the folder as `source`

Not checked: whether Codex still runs the plugin's hooks from the installed copy while its marketplace is removed, and Claude Code's removal when the marketplace is declared in project or local scope.

### Sign-in

Plugin and marketplace commands ran in a fresh `CLAUDE_CONFIG_DIR` that was not signed in (probe, 2.1.316), and in a `CODEX_HOME` with no `auth.json` (probe, 0.166.0).

## A disposable config folder

**Codex** (probe). `CODEX_HOME` points the CLI at another folder. With only a copy of `auth.json` in it, `codex exec` ran a session and wrote its state there; the real `config.toml` was unchanged, by hash, and gained no entry for the probe folder. Plugin and marketplace commands wrote only to that folder. A `hooks.json` placed there did not run until it was trusted: an unattended run skips untrusted hooks without saying so. Trusting it once in an interactive session with `/hooks` recorded a hash per hook entry in that folder's `config.toml`, and unattended runs then ran it. The hash covers the entry in `hooks.json`, not the script it names: changing the script kept the trust. The CLI also has a flag that runs hooks without recorded trust for one invocation; it was not used.

The real `config.toml` can change during a run for unrelated reasons, such as the desktop app updating itself, so compare it for entries naming the run's folders, not by whole-file hash.

**Claude Code** (probe and docs). `CLAUDE_CONFIG_DIR` points the CLI at another folder. Plugin and marketplace commands wrote only to that folder, and the real marketplace and plugin files were unchanged, by hash. A fresh folder is not signed in (`claude auth status`), and on macOS the sign-in is not a file that can be copied in. The docs give a folder-trust field in the user config file and say an unattended run never shows the trust dialog; they don't say whether such a run records trust.

### Signing in to a disposable folder

**Claude Code** (docs). `claude setup-token` makes a one-year token for scripts. It "does not save the token anywhere", and the CLI reads it from the `CLAUDE_CODE_OAUTH_TOKEN` environment variable. It needs a paid plan, uses the subscription, and "can only make model requests". Among credential sources it comes after a cloud provider, `ANTHROPIC_AUTH_TOKEN`, `ANTHROPIC_API_KEY` and `apiKeyHelper`, and before a stored sign-in. Bare mode does not read it. With `CLAUDE_CONFIG_DIR` set, a stored sign-in's Keychain entry is keyed to that folder, so a different folder reads a different entry. Source: [authentication](https://code.claude.com/docs/en/authentication).

Probed, with no model request made (2.1.316):

- in a fresh folder with a clean environment, `claude auth status` reports `"loggedIn": false`; with `CLAUDE_CODE_OAUTH_TOKEN` set to a made-up value it reports `"authMethod": "oauth_token"`, so the variable is honored there
- a `claude -p` run in a fresh folder with no sign-in stops at its first request, costs nothing, writes only inside that folder, and records no folder trust in that folder's `.claude.json`

**Codex** (docs and probe, 0.166.0). `cli_auth_credentials_store` chooses where the sign-in is kept: `file` (`auth.json` under `CODEX_HOME`), `keyring`, `auto` or `ephemeral`. The docs describe copying `auth.json` to a machine without a browser; they don't say what happens when two folders refresh the same sign-in. In a `CODEX_HOME` with no `auth.json`, `codex login status` prints "Not logged in" and exits 1. Source: [authentication](https://learn.chatgpt.com/docs/auth).

### Hooks and trust in a disposable folder

**Claude Code** (probe, 2.1.316). A plugin given with `--plugin-dir` ran its `SessionStart` and `UserPromptSubmit` hooks in a fresh, untrusted folder under `-p`, with no install, enable or trust step. With `projects["<path>"].hasTrustDialogAccepted` and `hasCompletedOnboarding` set to `true` in the folder's `.claude.json`, the terminal interface in a fresh folder went straight to its prompt, with no first-run screen or trust dialog; only the first field is documented.

**Codex** (probe, 0.166.0). A plugin installed from a local marketplace folder lands in `plugins/cache/<marketplace>/<plugin>/<version>` under `CODEX_HOME`. An unattended run there with the plugin's hooks untrusted ran none of them and said nothing. Replacing the installed copy kept trust only when every file was identical: since 0.164.0 Codex stores a fingerprint of the installed folder with each trusted hook (`trusted_content_hash` in `config.toml`), and a changed skill file, with `hooks.json` untouched, dropped trust for every hook.

### Who sent a prompt

**Claude Code** (probe, 2.1.316). A prompt typed into the terminal interface is recorded in the session's transcript with `origin.kind` `human`; a prompt given with `-p` has no such tag. This held in a fresh config folder driven through a pseudo-terminal. A test of behavior that depends on who sent a message has to use the interface.

### What a session passes to a session it starts

**Claude Code** (probe, 2.1.316, desktop app). A shell command run by an agent session inherits that session's app environment: its account and organization ids, its session id, a messaging socket and token, and switches such as the one that turns on bare mode. A CLI started from that shell with another `CLAUDE_CONFIG_DIR` wrote those account ids into the other folder's `.claude.json`. A session started for a test needs an environment built from nothing, not a copy with names removed.

Not checked: a session signed in by token in a disposable Claude Code folder, under `-p` and in the interface; whether a signed-in `-p` run records folder trust; whether `codex login` with `CODEX_HOME` set signs in only that folder; Codex's terminal interface under a pseudo-terminal.

## A session's name from a hook

**Claude Code** (observed in the desktop app, 2026-11-09; one session's own record and one probe on a live session). A `sessionTitle` in a prompt hook's answer sets Claude Code's own title for the session, which its transcript records. A prompt that arrives as a message from another session runs that hook as a typed one does. The desktop app's sidebar keeps a title of its own, whose source it records as set by the app or by its rename tool. Once an agent has set the title with the app's rename tool, a later name from the hook changes Claude Code's title and leaves the sidebar's as it was: an orchestrator's sidebar kept an old effort's name for hours after the hook had named it for its initiative, and a probe name given by the hook never reached the sidebar.

Not checked: whether the sidebar follows a hook's name in a session whose agent never used the rename tool. Every session the hook has named so far also had its agent use the tool, so the record can't say. Until that's known, a bind still asks the agent to rename its session.

## A bare argument to PowerShell

`pwsh` treats a first argument with no parameter name as a script file: `-File` "is the default parameter if no parameters are present but values are present in the command line" ([about_pwsh](https://learn.microsoft.com/en-us/powershell/module/microsoft.powershell.core/about/about_pwsh)). The page for Windows `powershell.exe` does not state its default.

Not checked: `powershell.exe` on Windows.

## Agent instruction files

**Claude Code** (docs) reads a repository's `AGENTS.md` when no `CLAUDE.md`, `.claude/CLAUDE.md` or `CLAUDE.local.md` exists in the working folder or above; it needs 2.1.277 or later, and a setting can load both. Source: [memory](https://code.claude.com/docs/en/memory).

**Codex** (docs) reads one file per folder from the project root down to the working folder, preferring `AGENTS.override.md`, and stops adding files at 32 KiB combined by default. Source: [AGENTS.md](https://learn.chatgpt.com/docs/agent-configuration/agents-md).

## Independent workers in desktop apps

A worker has to be a session the owner can see and steer in their desktop app, never a run only its dispatcher sees, because a run the owner can't see they can't stop or redirect. On one project a Claude dispatcher ran a worker all day as background CLI runs and the owner never saw it. Each provider guide gives the route that puts its workers in the app:

- **Codex.** A short CLI launch turn, then that thread opened in the Codex app, with the brief and follow-ups by queue ([Codex workers](codex-workers.md)).
- **Claude, from a dispatcher in the Claude desktop app.** The app's own session tool, with the worker's folder, model and effort. The worker is in the sidebar from its first turn. Observed on Windows on 2026-11-24 ([Claude workers](claude-workers.md#from-the-desktop-app)).
- **Claude, from any other dispatcher.** A persisted CLI launch whose first turn only activates and proves the guard, handed to the desktop app with `claude --desktop --resume <id>` as soon as that turn ends, with the brief as the first follow-up ([Claude workers](claude-workers.md#from-anywhere-else)).

When a Claude worker can't be put in the app, the dispatcher tells the owner which one and why, then keeps it in the CLI. When a Codex thread can't be opened in the app, the dispatcher reports the failed handoff and waits, and doesn't run the brief in the CLI: that would skip the app-side guard proof, and if the app did take the thread, a CLI resume would be a second writer on it.

## Worker model and effort

A worker launch that names no model and reasoning effort inherits the host's: Codex's `config.toml`, or the Claude dispatcher's own session. On 2026-11-12 two Codex workers launched that way ran on the costliest model at high effort and used up the owner's Codex quota in an afternoon. So every launch names both. The default is the newest standard model at medium effort, Opus for Claude and Sol for Codex; anything higher is a choice with the reason in the brief.

Enforced by the guard (`guard/launch.rs`), from the command or tool input only, never the host's config:

- **Codex CLI.** Any `codex` run that starts a turn (bare, a prompt, `exec`, `e`, `review`, `resume`, `fork`, `exec resume`) needs `-m`/`--model` or `-c model=…`, and `-c model_reasoning_effort=…`. Read through `.cmd`, `.ps1`, `npx`, `Start-Process`, `sh -c` and the other wrappers the guard reads. Management commands, `queue`, help and `cloud` pass.
- **Claude CLI.** Any `claude` run that starts or resumes a session (bare, a prompt, `-p`, `--bg`, `-r`, `-c`, `--from-pr`) needs `--model` (not `default`) and `--effort`. Management subcommands, help, `--cloud` and the desktop handoff `claude --desktop --resume <id>` pass.
- **Claude desktop's session tool** (`…__start_session`). A fresh local or SSH start, or a proposal of one, needs `model` and `effort`. `context: "fork"` is refused, since a fork can't take either and keeps the caller's. One that asks for a higher effort than the hook input's `effort.level` for the calling session is refused too, because the app caps it (below).

Checked at binding: `astrolabe activate --effort <n> --worker` needs `--model` and `--reasoning`, refuses either one when it differs from what the hook input names, and writes the pair to the effort's `runs_on`. Codex's hook input names the model and not the effort; Claude's names the effort as `effort.level` and not the model (its [hooks reference](https://code.claude.com/docs/en/hooks) puts `model` on SessionStart only). So each host checks one of the two, and the other is declared. This refuses the binding, not the launch: by then the worker has run a turn. It stays as the backstop for a capped start the guard can't see.

Probed on Windows on 2026-11-12 with the installed build: a bare `codex exec` was denied and the same launch with `-m gpt-6.1-sol -c model_reasoning_effort=low` ran on that model; the desktop app's `start_session` with no model or effort was denied in the hook, and with both it went through; a Codex worker on `gpt-6.1-sol` that declared `gpt-6-astra` was refused binding; a Claude session at medium that declared `ultra` was refused binding.

Not enforced, only documented:

- a session the owner starts by hand in an app
- a cloud start (`target: "cloud"`, `claude --cloud`, `codex cloud`), which ignores or doesn't take these settings
- starting a proposed session by `proposal_id`, and a title-only `offer`: the values were fixed when it was proposed, or go with the brief, and the guard can't see them
- `hand_off_to_session`, which moves this session's own task on its own settings
- the Codex app's `create_thread`: the app tool accepts `model` and `thinking`; hook enforcement on this path is unverified
- turns the Codex app runs after `codex queue`: one Windows worker kept GPT-6.2 Sol at medium on its first queued turn ([worker check](codex-workers.md#1-run-the-launch-turn))
- a child started with `--bare` or `--safe-mode`, whose hooks are off, so activation can't check it
- anything when the hook didn't run (see [a hook that times out or fails](#a-hook-that-times-out-or-fails))

The [Codex worker workflow](codex-workers.md) is the one way to start a Codex worker from another agent: a short CLI launch turn, opening that thread in the app, then the brief and follow-ups by queue. The [Claude worker workflow](claude-workers.md) covers the desktop app's session tool for a dispatcher in that app, and otherwise persisted CLI dispatch with a Desktop handoff after the first run, with the CLI kept as its fallback. Each guide records what was checked and what wasn't, including app restarts and concurrent writers. A worker started with the Claude app's tool is linked to its dispatcher, which gets its reports; neither guide establishes native nesting for a worker started any other way.

### The desktop app caps a session start at its caller's level

**Claude desktop app** (docs, 2026-11-18). The session tool's own description says its `effort` is a "reasoning effort at or below yours", and its `model` "same family or cheaper than yours; anything higher is ignored". Observed the same day on Windows: a dispatcher that asked for a worker at high got one at medium, and activation refused the worker's binding after its first turn. The CLI's `--model` and `--effort` have no documented cap, but a CLI worker started from a Claude dispatcher's shell hasn't been tested ([Claude workers](claude-workers.md)).

The guard reads only the effort: a tool call's hook input names the caller's effort and not its model, so a model above the caller's still starts on the caller's and is caught at binding.

**Codex** (docs, 2026-11-18). A subagent inherits the parent's model and effort unless the spawn or `agents.default_subagent_reasoning_effort` sets them, and an explicit spawn effort wins; no cap is documented ([subagents](https://developers.openai.com/codex/subagents), [config reference](https://developers.openai.com/codex/config-reference)). A `codex exec` worker is a separate process. Nothing is denied for Codex.

Not checked live: a start above the caller's model or effort in the desktop app, with the session it actually started.

## Asking once, and seeing each worker arrive

**Claude desktop app** (the session tool's own instructions to the agent, 2026-11-19). A start made in a turn another session's message or an automated event began is refused; the agent may only propose it, and the owner starts it. The one exception is a turn the app opens when sessions this one started have reported, right after the owner's own turn or another such turn: there, a step the owner asked to have in its own session may start, in the same project only. In the 2026-11 audit the refusal made the owner say "start" again for each later worker, and a dispatcher couldn't tell whether a worker had appeared, bound or stalled.

So, whatever the route:

- At plan approval the dispatcher asks the owner once for every worker start the plan needs, now and later, naming each. That yes, in the owner's own turn, is what lets the later starts through the exception above, so the dispatcher doesn't ask per start. The yes covers starting them, not the check-ins the effort's involvement asks for: on "check in at each step" the dispatcher still reports and waits between steps. If the app still refuses a later start, the dispatcher proposes it and tells the owner which one waits.
- A worker's first save, made as soon as it has read its brief, is its arrival. It writes that on its own effort, so the dispatcher never writes a live worker's note. Binding alone stamps the note only when its status or `runs_on` changes, so it isn't the signal. A worker whose brief says not to save, such as a reviewer, doesn't save; its first report is its arrival.
- The dispatcher watches for each worker's turn end, using the provider guide's way of seeing one, and reads the member with `astrolabe effort read <n>` as soon as it comes. Before it ends a turn with a worker live, it arms a timed background wait on the worker's note; where an exit can't wake it, it keeps the turn open and checks. It waits for that event rather than checking at its own next turn: the owner may write again seconds after a start, and a Codex worker's brief runs only after its launch turn. With no first save there (or no first report, for a worker told not to save), it tells the owner that worker hasn't arrived, and doesn't start a second worker for that effort until it knows why. Other starts go ahead.
- It tells the owner only what it has read. "Building" or "almost done" comes from the worker's own save or report, never from the brief or another session's relay, because a worker that stopped looks the same as one still working until its effort is read. In the 2026-11 lesson, a worker saved itself blocked within five minutes, and the owner heard it was still building until they asked.
- A worker saved blocked, or in review waiting on a question, waits on its dispatcher. The dispatcher brings that question to the owner at once, in its next message, with what the worker needs and what waits on it, unless the owner has already answered it; then it answers the worker itself.
- A brief quotes the owner's approval, in their words, for each step the repo's rules or the worker's app make it ask before taking, such as a branch, a commit, or a headed run, or it gives a fallback that needs none, such as uncommitted work in the worker's own worktree. A worker that can't show that approval asks again or stops: in the 2026-11 lesson a worker's automatic approval review refused a branch the owner had approved only in the dispatcher's chat. A follow-up that drops a step says so, so the worker doesn't ask the owner for an approval it no longer needs.
- The launch turn sets the worker's title to the numbered name activation prints, the effort's number then its title, before it stops, wherever the worker can rename itself. A brief never names the chat itself: where it repeats the title step, it gives that same numbered name. In the 2026-11 lesson, a launch told to activate, reply and stop left the rename to the next brief, which named the chat without its number. Each provider guide gives its launch form.
- A Codex worker gets its brief only once `astrolabe codex-hooks` exits 0 and its first hook reply shows it bound ([Codex workers](codex-workers.md)).

Tried live on 2026-11-19 from a turn another session began, with no yes from the owner in that session: auto mode's permission check stopped the start before the app's own rule answered. Not checked live: a later start after the owner's one yes, in the turn the app opens when a worker reports.
