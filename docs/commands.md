# Command reference

Exact syntax and options for the installed program and agent-session commands. For everyday tasks, see [Using Astrolabe](usage.md); for setup, see [installation](install.md).

- [Run the installed program](#run-the-installed-program)
- [Machine and repo setup](#machine-and-repo-setup)
- [App permission setup](#app-permission-setup)
- [Install the program](#install-the-program)
- [Update](#update)
- [Board and notes](#board-and-notes)
- [Load an effort](#load-an-effort)
- [Allow one approved command](#allow-one-approved-command)
- [Create an effort](#create-an-effort)
- [Create an initiative](#create-an-initiative)
- [Save an effort](#save-an-effort)
- [Journal](#journal)
- [Hook entry point](#hook-entry-point)

## Run the installed program

Setup, board and notes commands run through the installed executable. For example, to check machine status:

macOS / Linux:

```sh
"$HOME/.local/bin/astrolabe" status
```

Windows (PowerShell):

```powershell
& "$env:USERPROFILE/.local/bin/astrolabe.exe" status
```

Replace `status` with the arguments below. The current installer and hooks use the name `astrolabe`; the full path avoids depending on PATH. Agents can run these commands too, except `on` and `off`, which belong in your own terminal.

[Agent-session commands](#load-an-effort) instead use the literal name `astrolabe`. The plugin intercepts them; they don't need an executable on PATH.

## Machine and repo setup

| Arguments | Result |
| --- | --- |
| `--version` | Print the program version. |
| `--help` or `-h` | Print top-level syntax. Running without arguments does the same. |
| `on` | Enable Astrolabe for the machine. Requires registered notes. |
| `off` | Disable the machine's hooks. Instructions already delivered to a session remain in its context. |
| `status` | Show the machine switch and, where Codex has Astrolabe's plugin, whether Codex still runs its hooks. For the loaded effort and guard proof, use `astrolabe activate --status`. |
| `notes init <folder>` | Create, commit and register notes, including the first effort, **Fill in your notes**. Requires Git commit identity, an unregistered machine, and a new or empty folder (a fresh clone of an empty repo also works). |
| `repo add agent <checkout>` | Register an existing notes Git checkout on this machine, replacing any previous registration. |
| `repo add <name> [<checkout>]` | Register a project; omit the checkout to use the current repo. |

Project names use ASCII letters, digits, `-`, `_` and `.`, and cannot start with `.`. `agent` is reserved for the notes checkout.

For a project with a remote, registration writes the remote into `knowledge/repos/<name>.md`, so other machines can recognize the project. That edit is left uncommitted. A project without a remote gets a local binding; it also needs a repo note before an effort can load. See [adding a project](usage.md#add-a-project).

## App permission setup

`setup codex [--apply] [--check] [--reviewer user|auto_review] [--config <file>]` previews host permission settings using the registered notes checkout. `--apply` explicitly saves them; `--check` tests the saved profile in the installed CLI sandbox. The default reviewer is the existing one, or `user` when unset. Nothing launches an agent session or adds project trust.

`codex-hooks [--codex-home <folder>]` says whether Codex still runs Astrolabe's hooks, and exits 0 only when it does. Since 0.164.0 Codex stores, with each hook you trust, a fingerprint of the whole installed plugin folder, and silently skips the hook once any file there differs. This command computes the same fingerprint for the copy Codex runs and compares it for each hook in that copy's `hooks.json`, reading Codex's files and never writing them. The answer is that hooks run, that trust was lost because the plugin changed, that they were never trusted, that they're turned off, or that the files can't settle it. `--codex-home` defaults to `CODEX_HOME`, then `~/.codex`. The board shows a lost trust under Needs you and the other answers as a quiet line.

Repeated application leaves correct configuration, the ownership record and backups untouched. A changed notes registration replaces only a root setup itself added. Unrelated settings and comments stay, and changed existing configs get a backup. Malformed settings, unknown legacy sandbox options, a modified managed profile or a non-workspace sandbox are refused without replacing the config. A failed check after application reports that the setup was saved.

`--config` changes the destination; normal setup honors `CODEX_HOME`, or uses the user's `.codex/config.toml`. Ownership and recovery metadata live in Astrolabe's local state. Use a separate state folder for isolated tests. The command is an optional installation step, never called automatically by an installer or hook. See [the host setup guide](codex.md) for desktop mode selection and check limits.

## Install the program

`install [--dir <folder>] [--force]` installs the executable you invoked; it does not download a release or install the plugin. Normal installation uses your user-local bin folder, matching the hooks. It replaces only a program its receipt recorded, and moves the `astrolabe-trial` copy that 0.5.0 also installed into the backup folder. A local build won't replace a published release or nightly, since it may be older; `astrolabe update` gets the newest published build, and `--force` installs the local one anyway. `--dir` is for isolated testing and does not change where the hooks look. See [installation](install.md#1-download-and-install-the-program).

## Update

`update [--app claude|codex]... [--channel release|nightly] [--dry-run] [--force]` moves the program and the plugin together. It works out the channel from where your plugin comes from now: a release tag such as `v0.5.0` means **release**, and anything else (`main`, `nightly`, a local folder) means **nightly**. With no plugin registered yet, it follows the program's own channel. `--channel` picks one and switches to it.

`--app` limits the plugin steps to the apps named, once each or repeated; an app it names must have its command on PATH. Without it, every app whose command is found and that already has the Astrolabe plugin is updated; an app with none is skipped and named. Only `--app` adds the plugin to an app, which is how the install guide installs it: registered at the same release as the program, in the app you chose.

- **release** installs the newest published release and registers the plugin at its tag.
- **nightly** installs the rolling `nightly` prerelease, which every push to `main` replaces, and registers the plugin at the `nightly` tag, the same commit as the program.

It verifies the running installation against its receipt before downloading. A repo build hands off to the verified user-local installation; a receipted custom installation updates in place. Missing or damaged installations stop with a repair message. It runs the published installer, which checks the download, keeps a backup and refuses files it didn't write. Then, in each app whose command is on PATH (`claude`, `codex`), it brings the plugin to the same build. It skips an app it can't find, or one with no Astrolabe plugin that `--app` didn't name, and says so. It also leaves alone an app whose own record of the marketplace it can't read, such as a Codex `config.toml` that isn't valid TOML, and names the file; the program still updates. With neither app found, it updates only the program. If the installer stops, the message says what it left: the previous program, the new one, or an installation waiting on recovery.

An app whose marketplace already follows the channel's tag keeps its registration. The command refreshes that marketplace, then compares the app's installed copy of the plugin with the marketplace's, file by file. If any file differs, it reinstalls the plugin: Codex replaces the copy when the plugin is added again, and Claude Code needs it uninstalled first, which keeps the plugin's saved data. The marketplace is never removed for this. Afterwards it compares the copies again, and fails with the commands to run if they still differ, since an app can report success for a copy it left alone. Both apps keep the installed copy by the plugin's version, and that version stays the same across nightlies, so the apps' own update commands report a changed nightly as current. The command says it's already up to date only when the program is the newest build and every app's copy matches.

An app whose marketplace follows another tag, a branch or a folder has to be registered again, because neither app moves a marketplace to another ref in place. The command first checks that the target tag can be fetched, and changes nothing in that app if it can't. Then it removes as little as each app allows: in Claude Code the plugin with its saved data kept and the marketplace's user-scope declaration, in Codex only the marketplace. It adds the marketplace at the target tag and installs the plugin. If one of those fails, it puts the previous registration back when it can, and either way prints the exact commands that finish the move or restore the old registration.

`--dry-run` prints what it would do and changes nothing; it compares with each marketplace as it stands, without refreshing it. `--force` runs the installer and reinstalls the plugin even when everything already matches; it doesn't remove a marketplace that already follows the target. Restart your apps afterwards; in Codex, review the changed hooks.

### Update offers

A published build checks for a newer one on its own channel at most once a day, and only for a command you type in your own terminal: `on`, `off`, `status`, `efforts`, `repo`, `setup`, `notes` and `home` (not `home --serve` or `--preview`). The check runs in the background, so the command never waits for it; the answer is kept in `updates.json` in the machine's state folder, and the next command uses it. When a newer build is there, that command first asks whether to update. Yes runs `update` on the program's channel and then runs your command once with the new program. No, or just Enter, runs your command and doesn't ask about that build again; a newer build asks again. Close your agent sessions before saying yes, since updating reinstalls the plugin.

Nothing is checked or asked unless input, output and errors are all a terminal, the program was started by a shell, and nothing above that shell is an agent app, Node.js or Git. Hooks, agents, CI, pipes, `update`, `install` and `--version` never check. A build from source names no commit, so it's never offered one. A failed check is quiet and waits a day. Set `ASTROLABE_NO_UPDATE_CHECK` to anything to turn offers off.

## Board and notes

### `home`

Write the standalone `home.html`, ensure the local board server is running, and print its path and address. The plugin starts the server automatically during normal use. When the program file is replaced, as by `update` or `install`, the running server starts the new program on the same port within a few seconds and exits, and an open board reloads itself.

| Option | Effect |
| --- | --- |
| `--open` | Open the board in your browser. |
| `--serve` | Run the server in the foreground. If one is already running, print its address and exit. |
| `--preview` | Run a second, read-only server beside the machine's, for trying a build: print its address and serve until stopped. It takes a free port unless `--port` names one, and `--port`, `--theme` and `--palette` apply to that run only; nothing is saved, `home.html` isn't written and the notes aren't pulled. It can't be combined with `--serve`. |
| `--port <number>` | Save the port for this machine; default `4747`. |
| `--theme auto\|light\|dark` | Save the theme; default `auto` follows the system. |
| `--palette iris\|ember\|slate\|moss\|graphite` | Save the palette; default `iris`. |

Options combine. A browser's saved appearance choice takes precedence in that browser.

The home dashboard puts work needing attention and active efforts first, each section
a grid of cards that fits the window. Every section folds at its heading, and the
browser remembers the folds. The sidebar opens the overview, efforts, initiatives,
drafts, journal, lessons and searchable notes. A lesson or draft written as a file and
not committed yet is marked "not committed" until the next save on that machine commits
it. Click the Astrolabe mark to return home;
a note's back link returns to the view that opened it. Earlier journal updates and
recently closed work expand in place.

The palette menu beside the light/dark toggle offers Iris, Ember, Slate, Moss and
Graphite. It also includes **Follow system appearance**. Palette and appearance are
remembered independently in each browser. Live updates retain the current view,
reading position and folds. If an update can't be loaded, the sidebar says
the page is showing older content until the next change or reconnect loads it.

```sh
"$HOME/.local/bin/astrolabe" home --open --theme dark
```

### `inbox`

Print the open requests in this machine's notes. The command takes no arguments. It reads the board data without starting a server, fetching updates, writing files or calling an agent.

- Notes warnings come first, including recorded pull and push failures and commits known to be missing locally. A recorded failure can outlast a successful pull until the next successful push. An empty list only describes the local copy.
- **Needs you** combines open efforts and initiative pages with an `owner:` wait, newest save first. The request links to its note. A later save can keep an older request, so the time and agent identify the last save. A missing time sorts last.
- **Reviews to check** lists reviews whose wait names neither review nor landing, and those the board flags as already merged. An explicit request for you stays under **Needs you**. Work blocked on an agent is outside this list.

Running `astrolabe inbox` in a terminal leaves all waits alone. In a bound conversation, [a reply can clear a request](#save-an-effort) before the command runs.

### `efforts [--repo <name>] [--all] [--json]`

Print board data as JSON. By default, effort rows exclude `done` and `abandoned`; `--all` includes them. `--repo` filters effort rows only. `--json` is accepted and changes nothing, as the output is JSON either way. Any other argument, or a `--repo` with no name, is refused.

The output contains `efforts`, `initiatives` (each page with progress counted from its members), `initiative_attention` (the pages waiting on the owner), `initiative_titles` by slug, `legacy_initiatives` (unfinished groups whose efforts name an initiative with no page), `today`, today's raw `journal` and parsed `journal_lines`, `notes` warnings, `lessons` and `drafts`. A lesson or draft that isn't committed in the notes yet carries `"uncommitted": true`; the field is absent otherwise. A lesson an effort names carries `answered_by` with that effort's `number`, `title`, `status` and `file`, preferring one that isn't done or abandoned, then the newest; an effort row that names lessons carries them as `lessons`, and one whose note keeps a goal carries it as `goal`. Both are absent otherwise. `--repo` also filters initiative pages by their own repo, and legacy groups to that repo's efforts; a page's progress still counts every member. Initiative titles, journal entries, warnings, lessons and drafts are not filtered by repo.

### `notes status` and `notes sync`

`notes status` reports unpublished changes, divergence and unfinished writes. `notes sync` retries pending writes and synchronization with the notes remote. See [troubleshooting](troubleshooting.md) for failures and [using another machine](usage.md#use-another-machine) for setup.

`notes merge-file <base> <ours> <theirs> <path>` is the merge driver Astrolabe's own pulls hand records to; Git runs it, not people. See [architecture](architecture.md).

Run `astrolabe notes sync` alone in an agent session: the plugin's hook recovers unfinished writes locally, starts background sync and reports whether it started. Use `astrolabe notes status` for the result. In a terminal without the hook it runs synchronization directly as before.

### `lesson close`

Run `astrolabe lesson close lessons/<name>.md --as "<disposition>"` alone in an agent session. The hook validates the request, pulls the notes, then appends the disposition as the refreshed lesson's last line, commits only that lesson, removes it in a second commit and requests background sync. Both commit subjects name the lesson; unrelated staged work stays staged. Interrupted closes resume through the notes recovery path without repeating the disposition.

The path is relative to the notes checkout and must name a Markdown file inside `lessons/`, without symbolic links. A missing file, an outside path, a non-Markdown file or an empty disposition is refused without changes. The disposition must be one line. Without hook interception, the command closes nothing.

## Load an effort

These commands run through the plugin in an agent session with Astrolabe on. Normally you ask the agent to **pick up 12** and it handles the command.

| Command | Result |
| --- | --- |
| `astrolabe activate --effort <number>` | Load the effort and bind it to this session. |
| `astrolabe activate --effort <number> --worker --model <model> --reasoning <effort>` | Load the effort for a dispatched worker, naming the model and reasoning effort it was launched with. Without both it's refused; a model or effort other than the one the app's hook input reports is refused too, and the pair is written to the effort's `runs_on`. The worker saves that effort's state, decisions and pieces, and nothing else: no journal line, no new effort or initiative, no other effort's record, no lesson close. Its dispatcher does those. Whoever sees the effort's finish line met marks it done: the worker with its own save, or another session after `effort read <number>` with `effort save --effort <number> --status done` and a Current state body. While the worker is live, only it saves the note, apart from the close. Once another session closes it, the worker's saves to it are refused, so a copy from before the close can't reopen it. Across machines, a save made before the close has synced can still reopen it; see the [architecture guide](architecture.md). |
| `astrolabe activate --initiative <slug>` | Bind to an initiative page. A quoted title also resolves; workers and subagents cannot bind. Missing involvement and authority default to `check in on bigger plans` and `edit`. |
| `astrolabe activate --full` | Print the loaded effort's or initiative's whole text, as a session start gives it. Changes no binding; a session runs it when a rebind's short form left out text it no longer has. |
| `astrolabe activate --status` | Show the loaded effort or initiative and this session's guard proof. |
| `astrolabe activate --off` | Unload the effort or initiative; the machine switch and guard stay on. |

Run each command alone. The notes checkout can load any effort or initiative; a project checkout loads records for that project. Running the executable outside the hook does not bind a record.

## Allow one approved command

Run `astrolabe allow --once "<exact command>" --said "<the owner's words>"` alone through the plugin's hook, with or without an effort loaded. Use literal quoting for your shell. It records a five-minute lease for one force push or GitHub write that the guard would otherwise deny. Use a direct `git` or `gh` invocation; chained commands, shell wrappers, expansion and other guard reasons are refused. Running the executable outside the hook records nothing.

Run the approved command byte for byte in the same session and working directory. The hook consumes the lease before letting it through, even if execution then fails. Minting and using a lease each append a line with the command and quote to the existing denial log. The hook can't read chat: the quote records the agent's claim of the owner's words.

## Create an effort

`astrolabe effort new` creates and commits a note, assigns its number and binds it to the session. It requires a title and a goal in the body:

```sh
astrolabe effort new --title "Fix failed uploads" <<'ASTROLABE'
Let people retry failed uploads without losing their selection.
ASTROLABE
```

The goal is the note's first Current state, and it's also kept under the title, where later saves leave it, so the effort still says what it was for once its state is rewritten. Efforts filed by `initiative new` keep theirs the same way. An initiative's page describes a member that joined after its list was written by that goal, or by the first sentence of its Current state when an older note keeps none.

| Option | Values and default |
| --- | --- |
| `--title "<title>"` | Required, nonempty title. |
| `--repo <name>` | Required from the notes checkout. In a project checkout, omit it to file under that project, or name another repo, registered on this machine or with a repo note that lists a remote. An unknown name is refused with the names it takes, and so is `agent`, the notes checkout's own. Filed for a repo other than the folder's, the effort is checked as a load in that repo would check it, apart from the folder (so a repo without its repo note is refused), then committed but not bound to this session, which keeps what it had, and its branch and head stamps are left blank; a session in that repo loads it. |
| `--status <state>` | `proposed`, `ready` or `active`; default `active`, or `proposed` when filed for a repo other than the folder's. |
| `--involvement "<value>"` | `each step`, `check in at plan`, `check in on bigger plans` or `autonomous`; default `check in on bigger plans`. |
| `--authority <value>` | `read`, `edit` or `push`; default `edit`. |
| `--finish "<form>"` | The event that finishes the effort, stored as its `finish` property: `merged` (the default, `done when merged`; under an initiative whose page names an integration branch, `done when merged into <branch>`), `main` (`done when merged` even under such an initiative, for a member that has to reach main on its own), `look: <what>` (done when merged and the owner has looked at what's named, on the integration branch when there is one), or, with nothing to land, `findings` (done when the findings are written) or `accepted` (done when the owner accepts them). A session gets it beside Current state, and a board card shows it when it isn't the default. A note without the property reads as the default. |
| `--initiative "<name>"` | Optional grouping; default empty. Existing page titles and aliases are stored as their canonical slug. A name without a page is refused; file it with `astrolabe initiative new` first. |
| `--priority <label>` | Default `none`. The board recognizes `low`, `high` and `urgent` (`top` also sorts as urgent); other labels sort normally. |
| `--issue <n>` | The GitHub issue the work answers, a Linear issue ID such as `ROU-12`, or a list such as `"5, ROU-12"`; default none. For a GitHub issue the session context says to end the landing commit with `Fixes #<n>`, because the landing script pushes straight to main with no pull request, and GitHub closes an issue only when a closing keyword in a commit reaches the default branch. For a Linear ID it says to name the ID in the subject of the landing commit that finishes the work, because that subject becomes the merge request's title and Linear closes the issue when a merge request with its ID in the title merges. A landing that leaves work open says `part of ROU-12` instead, which links the issue and keeps it open. Marking the effort done reports any issue main doesn't close or name, and `part of` doesn't count as naming it. In a repo whose [note names a Linear team](usage.md#track-a-project-in-linear), sessions are told to pass this flag. |
| `--lesson lessons/<name>.md` | A lesson in the notes that the work fixes; repeat for several. Stored as the effort's `lessons` property, and marking the effort done closes each one (see [closing lessons at done](#closing-lessons-at-done)). The path is checked as `lesson close` checks it and kept in one spelling (`lessons/./a.md` is `lessons/a.md`). A lesson that isn't in the notes is refused with the open ones listed, and one named in a different case from its file is refused with the file's name. |

Involvement and authority follow the owner's instructions; see [choosing how the agent works](usage.md#choose-how-the-agent-works).

## Create an initiative

`astrolabe initiative new` files a page alone or with its efforts in one commit. Omit `## Efforts` for a page only. An Efforts section (any heading starting with "Efforts") accepts either new efforts, with a title and goal per paragraph (a line `finish: <form>` in a paragraph takes any `--finish` form for that effort and isn't part of its goal), or existing efforts, with each paragraph beginning exactly `effort <number>` and optional explanatory prose. Do not mix the two forms. New efforts start `proposed`; both forms write the canonical page slug as membership. Joins preserve every other part of each effort and allocate no numbers. Duplicate, missing or conflicting members refuse the entire operation.

Pages carry status, repo, involvement, authority, wait and save stamps, followed by Current state and Decisions, with Purpose when there is purpose text. The first save of a legacy page inserts missing managed sections and puts its unheaded purpose under `## Purpose`, preserving that text, links, fences and other sections. Existing Purpose headings are reused. Titles and slugs resolve ignoring case and surrounding `[[ ]]`; ambiguous titles or slugs are refused.

```sh
astrolabe initiative new --title "Saving and progression" <<'ASTROLABE'
A fresh profile plays from the first gallery to the final valley, and the hub remembers.

## Efforts and order
Progress facts file
The per-profile record: facts with reset generations and a union merge.

Route and locked levels
Which tool each level teaches, the route as data, locked cards with hints.

## What completion means
- A fresh profile reaches the valley and the ending records.
ASTROLABE
```

| Option | Values and default |
| --- | --- |
| `--title "<name>"` | Required. The initiative's title; its filename slug under `initiatives/` becomes canonical membership. |
| `--repo <name>` | As for `effort new`: required from the notes checkout, and names another repo from a project checkout. |
| `--involvement "<value>"` | Applied to the page and every new effort; default `check in on bigger plans`. |
| `--authority <value>` | Applied to the page and every new effort; default `edit`. |
| `--integration <branch>` | Optional. The playtest branch the members merge into before main, stored as the page's `integration` property. Each new member's finish line names it, as does a later `effort new --initiative` under the page, and the reply gives the orchestrator's rule for closing members on that merge. Efforts joined by number keep their own finish line. A name git couldn't read back as one branch is refused. |

The page is the orchestrator's record: state, cross-effort decisions, owner questions and the daily journal line live there, never in a separate orchestrate effort. Membership comes from efforts whose `initiative` property names the page; progress is derived from their statuses, never a checklist of efforts. Worker briefs and reports live under `.handoffs/<initiative slug>/` in the notes. A worker starts in a folder of its effort's repo, in a worktree of its own, and the orchestrator's text gives that folder of briefs as a full path.

Binding tells a session when its folder is the wrong place for its work: a worker bound in the notes checkout for another repo's effort, an effort with edit or push authority bound in a main checkout that has other worktrees, and an orchestrator for a one-repo initiative bound in the notes checkout. A session anywhere else is told nothing more.

The existing session binding stays unchanged. No journal line is written by filing. The reply gives the activation command and actual commit/sync outcome. A planning-only spike closes without `--initiative`; the page links it as provenance.

Bind with `astrolabe activate --initiative <slug>` and save with `astrolabe effort save`. That save replaces Current state, appends dated Decisions, and accepts `--status`, `--waits-for`, `--reason`, `--journal`, `--integration <branch>` (set or change the page's integration branch; empty clears it) and `--playtested <sha>` (the commit of the integration branch the owner played, stored as `playtested: <day> at <sha>`). The page appears in Needs you from an `owner:` wait. Its journal line is keyed by slug in the distinct `initiative:<slug>` namespace and replaces the previous line for the day, including after a merge. Initiative statuses are `proposed`, `ready`, `active`, `blocked`, `done` and `abandoned`. Done needs a nonempty acceptance statement in the body and every member done or abandoned; unreadable member records prevent closure. Pieces, ticks, plan replacement and initiative membership are unavailable on the page itself.

On a page with an integration branch, `effort read <number>` for an open member starts with the rule for closing it on its merge into that branch. It also flags a close the orchestrator missed: a member in review whose saved head is already in the integration branch, unless it waits on the owner's look, and a member still waiting on that look after the page's `playtested` commit, which holds its head. The board's card shows the same line, and the `efforts` JSON carries it as `missed`. Git answers from the member's repo checkout: the one registered on this machine, else the folder the command runs in when that's a checkout or worktree of the repo, so a board drawn from anywhere else shows no flag.

## Save an effort

`astrolabe effort save` updates the effort or initiative bound to this session and commits the notes. It takes a replacement Current state, any options below, or both. Omit the body to keep the existing Current state, unless the save changes status to active, review, blocked, done or abandoned: those transitions require a Current state body. Repeating the status on disk or omitting `--status` requires none. The same rule applies to initiative bindings, which have no review status. With `--effort <number>` it changes another effort instead; see below.

Without a notes remote, a successful save reports `saved locally; sync unavailable: no remote configured`. With a remote, `background sync started` means the background process was launched, not that a push finished. A launch failure is reported separately; the local save still succeeds.

```sh
astrolabe effort save --status active --journal "Added upload retries that keep the original selection." <<'ASTROLABE'
Failed uploads can now be retried without choosing the files again.

I kept the selection until the upload succeeds so a retry takes one click.

Ready for a look. Slow connections still need checking.
ASTROLABE
```

Write Current state as three short paragraphs: where it stands, choices and reasons, then what's next and what's unchecked. Keep it under 150 words, without label lines such as `**Status:**`.

| Option | Effect |
| --- | --- |
| `--status <state>` | Set `proposed`, `ready`, `active`, `review`, `blocked`, `done` or `abandoned`. Review means built and checked, waiting for review, acceptance or landing. |
| `--waits-for "<condition>"` | Record what needs to happen next. `owner: <the decision or action, and where to see it>` puts the record under Needs you, so it's only for something the owner can act on now; the save's reply says so when it sets one. A wait that only asks the owner to look (`owner: look at …`, `owner: please take a look`) or has nothing after `owner:` is refused, because it names nothing to decide, and so is any `owner:` wait from a session bound with `--worker`, whose questions go to its dispatcher. Required in the same command as `--status blocked`. On a record in review, the board groups it by its first review or landing word: `<who>: review …` waits for a reviewer, `<who>: land …` (or `merge`) for a landing, and `owner:` goes under Needs you; a review that names neither is accepted, shown under Wait not named, and its save's reply says which to name. Refused on a done or abandoned record, which waits on nothing. An empty value clears it. |
| `--reason "<reason>"` | Required with `--status abandoned`, and refused with any other status. Stored under Decisions as a dated `abandoned: <reason>` line, so it stays after later saves replace Current state. |
| `--decision "chose X over Y: reason"` | Append a dated decision. Repeat the flag for several; each is recorded, in the order given. |
| `--journal "<entry>"` | Update today's journal line for this effort. A later save from the same machine replaces its earlier line. See [journal format](#journal). |
| `--plan-file <path>` | Replace the saved plan with a UTF-8 text file. |
| `--pieces-file <path>` | Replace the whole Pieces checklist with a UTF-8 text file; a leading `## Pieces` line is dropped. Every checked item must stay checked in the new list, or the save is refused with the missing ones; `--untick` is the way to reverse one. Unchecked items can change freely. |
| `--tick "<piece>"` | Check a piece, ignoring case and inline-code backticks, and stamp today's date after it, as `(2026-11-08)`; a piece already checked keeps its date. An exact label wins; otherwise the prefix must match exactly one unfinished piece. Ambiguous prefixes are refused with the matching labels; missing prefixes list the available pieces. Repeat to check several. |
| `--untick "<piece>"` | Uncheck a piece by its label or a unique prefix, ignoring case. The value must uniquely match across both checked and unchecked pieces, including longer labels. Repeat as needed. |
| `--initiative "<name>"` | Set the effort's `initiative` property; an empty value clears it. Existing page names resolve to their slug; unknown names are refused with a pointer to `astrolabe initiative new`. Omitting this option leaves membership untouched. |
| `--lesson lessons/<name>.md` | Add a lesson the effort fixes to its `lessons` property; repeat for several. One already on the list isn't doubled, and a newly named one that isn't in the notes is refused with the open ones listed. Available with `--effort <number>` and to a worker on its own effort. |
| `--effort <number>` | Save another effort. After `effort read <number>` in this session, a body replaces its Current state, `--pieces-file` replaces its pieces and `--tick` / `--untick` change them. Status, wait, reason, decision and initiative flags remain available. Journal and plan replacement are refused. The target must share the session's repo or an existing initiative with the bound record, or belong to the bound initiative page; the notes checkout can reach any repo. The bound record is untouched. |

A done save lists any unticked pieces in its reply without refusing the save. Keep a dated explanation of deferred or dropped pieces in the note.

### Closing lessons at done

A save that moves an effort to done from any other status closes each lesson its `lessons` property names, on the bound save and on `--effort <number>`, which is how another session marks an effort done. After the save's own commit, each lesson gets the same two commits `lesson close` makes: its last line becomes `Fixed by effort <n>, <title>, done <date>.`, then the file is removed. The reply lists each lesson closed. A lesson that's already gone is skipped and the reply says so; it never fails the save. When another effort that isn't done or abandoned names the same lesson, the reply names that effort. Abandoned closes nothing, nor does a done save of an effort that was already done. The `lessons` property stays as the record of what the effort closed.

Each file is closed once, under its name on disk, however often or in whatever spelling the property names it. The closes ride in the save's own recoverable write. If one stops after the save committed, the reply starts `Saved effort <n>, but closing its lessons stopped` and the next notes write, or `astrolabe notes sync`, finishes them without repeating a disposition; saving again isn't needed. A failed close leaves the lesson as it was, with no disposition line. A planned close whose lesson has since been removed, or edited, is skipped, so it never holds later writes back.

When `--status done` marks an effort with an issue done, the result says whether a commit on this checkout's `origin/main` (as last fetched) closes each issue. It names any issue no commit closes, so the issue doesn't stay open after the work lands. It doesn't contact GitHub.

A human reply in the bound conversation clears an active or blocked `owner:` wait at the next supported pre-command or Stop hook, moving the effort or the bound initiative page into In motion. This updates status only; the agent still interprets the reply and saves its progress. A reply does not grant approval. Review efforts, a worker's effort and unsupported or ambiguous transcripts leave the wait alone.

A save without `--waits-for` clears the previous waiting condition unless the effort stays blocked or in review. A done or abandoned record waits on nothing: a save that would leave one waiting is refused, and the board never shows one in Needs you. Give `--waits-for` again while still waiting; use `--status active` after an answer when automatic detection is unavailable. A session that binds to another record, or drops its own with `activate --off`, while the one it leaves still waits on the owner is told so, with the command that clears it. For example:

```sh
astrolabe effort save --status blocked --waits-for "owner: retry uploads, or fail the batch?" <<'ASTROLABE'
Blocked, waiting for the upload retry check.
ASTROLABE
```

After the condition is resolved:

```sh
astrolabe effort save --status active <<'ASTROLABE'
Active again after the upload check.
ASTROLABE
```

Pieces are a living list of landable outcomes, one independently checkable outcome per line. The agent writes them when the work starts, as its best current guess from the plan, and revises them on any save. A dispatcher writes each member's list from the plan as it files or starts it, before its worker runs, with `effort read <number>` and then `effort save --effort <number> --pieces-file <path>`, since filing can't carry a list; the worker keeps that list and revises it rather than writing its own. A one-step fix or spike needs none. Unticked lines can be added, reworded or dropped; a dropped line stays struck with its date and reason, as `- ~~Check slow connections~~ dropped 2026-11-08: covered by the retry work`, which the piece count skips. A line a save adds to an existing list, when that save doesn't also carry a plan, is tagged with the day it came, as `- [ ] Check slow connections (added 2026-11-09)`, so the up-front list still reads apart from what came later; the effort's page draws it as an "added" tag. A line whose words match one already there keeps that line's tag or its lack of one, and a new line in place of an unticked one that's gone counts as a rewording, in order, so only the lines left over are tagged. Ticking, unticking and matching ignore the tag. A tick means its outcome is met, which can be on a branch, and stamps the day; if landing is a deliverable, record it as a piece. File paths are relative to the session's working directory unless absolute. A pieces file uses Markdown checkboxes:

```markdown
- [x] Keep the upload selection (2026-11-08)
- [ ] Check slow connections
```

Flag values refuse `$`, backticks and inner double quotes. For a piece such as ``First repo note: `astrolabe repo add <name>` from that repo``, use an unambiguous prefix without changing the piece's text:

```sh
astrolabe effort save --tick "First repo note"
```

A refused effort command writes nothing. The reply's first line names the cause, such as running after another command in the same call, a pipe or a redirect. The second line is the one line to run instead, or the verb's form when no line can be offered; `--help` prints every accepted form. In a POSIX shell the status follows the reply: a refused or failed effort or notes command exits 1. In PowerShell it exits 0 either way, because a failing read wouldn't pass the agent app's read-only check (see [hosts](hosts.md#what-the-agent-sees-of-a-command-that-fails)). A save, new effort, initiative or journal line whose commit failed after it was planned says it isn't done yet: the write is kept, the next notes write tries it again, and running the same command again shows whether it landed.

Alternatively, put the plan below Current state after a line containing `## Plan`. Use that or `--plan-file`, not both. The plan's headings are adjusted to fit inside the effort note. A plan with its own Pieces checklist, at any heading level, has it lifted out: it becomes the effort's Pieces when the save gives no `--pieces-file`, and is dropped as a copy when it does. The effort's page draws the plan folded, as the record of what was approved, beside the live Pieces list; the note keeps it whole.

`save` has no flags for changing the title, repo, involvement, authority, priority or issue. Edit those in the effort note with the owner’s approval, then reload the effort to refresh its session context.

### Read another effort

Run `astrolabe effort read <number>` alone through the hook before writing another effort's Current state or ticks. It prints the full note and remembers its content hash for that number in this session, separately from the bound record. A worker can read only its own effort. Read and save use the same repository and initiative access rules.

```sh
astrolabe effort read 12
```

Then, as a separate command:

```sh
astrolabe effort save --effort 12 --status review --tick "Build and check" <<'ASTROLABE'
Built and checked, waiting for review.
ASTROLABE
```

If the note changed since delivery, the save refuses to overwrite it and prints the current note. Read that text before saving again; the refusal records the newly delivered version. A successful save advances that number's hash without changing the bound record's hash. `--journal` remains unavailable with `--effort`.

### Multiline input and quoting

The Bash/zsh examples above use the exact quoted delimiter `<<'ASTROLABE'`, with `ASTROLABE` alone on the closing line. In PowerShell, use a single-quoted here-string as the last argument:

```powershell
astrolabe effort save --status active @'
Failed uploads can now be retried without choosing the files again.

I kept the selection until the upload succeeds so a retry takes one click.

Ready for a look. Slow connections still need checking.
'@
```

A PowerShell here-string piped into `astrolabe effort save` also works. Use the same body formats for `effort new`.

Each recording command must run alone, without chaining other commands. Flag values can be bare words or double-quoted strings; they cannot contain `$`, backticks or inner double quotes. Put prose needing those characters in the body. The hook performs the write and replaces the command with a read of its result; direct executable calls don't record work. See [recording details](architecture.md#recording-work).

## Journal

With an effort loaded, use `astrolabe effort save --journal "<entry>"`. With no effort loaded, record a standalone finding:

```sh
astrolabe journal "Found that upload retries already keep the original file selection."
```

From the notes checkout, include `--repo <name>`; from a project checkout, omit it for that project or name another repo with it. A standalone entry is appended to today's journal and committed. `journal` is refused while an effort is loaded, so the entry can be attached to that effort instead.

Entries describe what changed or was learned, in past tense, usually about 25 words. The program rejects multiline entries, more than 40 words or two sentences, filenames and paths, references to “the owner”, and a closing status-only sentence such as “Merged.” Use “my” when writing in the owner's voice. The board already shows status.

Supply the entry as one double-quoted argument, or in a body using the [multiline input format](#multiline-input-and-quoting), never both. Even in a body, the journal entry must be one line.

## Hook entry point

`hook <event> --if-active` is called by the plugin, with the app's event JSON on stdin. Events are `session-start`, `prompt`, `pre-command`, `post-tool`, `stop` and `session-end`. Hooks do nothing while the machine switch is off. See [the hook manifest](../plugin/astrolabe/hooks/hooks.json) and [architecture](architecture.md#hooks-and-session-binding) for integration details.

[Installation](install.md) · [Troubleshooting](troubleshooting.md) · [Using Astrolabe](usage.md) · [Project overview](../README.md)

### File arguments in PowerShell

For `effort save --plan-file` and `--pieces-file`, PowerShell accepts literal Windows paths,
bare or quoted when they contain spaces: `astrolabe effort save --pieces-file "C:\notes\pieces.txt"`.
Create the file in a separate command first. POSIX shells can preserve backslashes with single
quotes, or use forward slashes. Paths are literal; shell expressions are not evaluated.
