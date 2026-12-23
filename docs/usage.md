# Using Astrolabe

Astrolabe keeps notes and records for you as your agents work. Your progress, decisions and preferences live together in your own notes repo.

## Start work

Open a session in your project and ask for work as usual:

> Fix the error when an upload fails.

The agent records the work in an **effort**. It keeps that note updated with progress, decisions and what comes next, and adds a short account of what changed to your journal.

A larger piece of work that you plan as several efforts becomes an **initiative**. The agent files a page with new or existing efforts, and the board derives progress from their statuses. A planning-only effort stays linked as background, outside the members.

When you ask an agent to implement the initiative, it starts a separate worker session for each independent ready effort and runs them in parallel. A change of a few lines with no new module, in its own repo, it makes itself. A worker waits for a prerequisite before starting the step that needs it. Workers that need exclusive use of the same runtime take turns there. You can ask for serial work or choose another workflow. A request to plan or file the initiative ends at filing.

The orchestrator keeps its state, decisions, questions and daily journal line on the page. Workers keep their own effort records. Whoever sees an effort's finish line met, the merge by default, marks it done then, never before. Each agent works within its authority, and the orchestrator lands reviewed changes when you have authorized landing.

For app visibility when an agent dispatches an independent worker, see the [app-specific worker workflows](hosts.md#independent-workers-in-desktop-apps). Opening a worker, placing it in the sidebar and retaining follow-up control are separate capabilities; the guides distinguish what was observed from what remains unchecked.

## Choose how the agent works

Tell the agent how involved you want to be:

- **Approve bigger plans:** review the approach to work of several steps or repos (each thing asked for is one) before it changes files, then let it run without stopping; a one-step change in one repo goes ahead. This is the default.
- **Approve every plan:** review the approach before it changes files, however small the work.
- **Check each step:** review each part before it moves on.
- **Work autonomously:** let it finish and report back.

You also choose its authority: **read** to investigate and report, **edit** to make changes and local commits, or **push** to share its branch. New efforts default to edit.

Authority applies to project changes and pushes; notes save and sync on their own at every authority level.

For example:

> Fix the broken links. Work autonomously and keep the changes local.

The agent records these choices with the effort, so they carry over when you resume it. Work with several steps keeps a checklist of pieces, written at the start, by the agent that hands the work out when there is one, and revised as it goes; a met piece is ticked with its date and stays. Built and checked work waits in review until review, acceptance or landing; blocked work needs something resolved before it can continue.

## See where things stand

Run [`astrolabe inbox`](commands.md#inbox) in a terminal. You'll see any warnings first, then requests from across your projects in order of last save, newest first. Each has a link to the note. Reviews that need checking appear separately. The command reads the local copy, so a change on another machine only appears after it syncs.

Astrolabe starts the board automatically. Open your [local board](http://localhost:4747/) or ask an agent to open it for you. The address above is the default.

The board shows what needs your attention, active work, what's in review (split into waiting for a reviewer, waiting to land, and a wait nobody named) or waiting, what you could pick up next, and parked ideas. Each is a grid of cards that fits your window, priority first and the latest updates next, and each section folds at its heading; your browser remembers which you folded. Open an effort to read its progress and decisions, or browse your other notes in the tree alongside it.

The journal gives you a short history of what changed. Both the board and journal update as agents record their work, including work recorded on your other machines: an open board pulls their saves about once a minute.

## Pick up an effort

Find the effort's number on the board, then tell an agent:

> Pick up 12.

It reads where the work stands and what's next, along with your project and machine notes. You can resume in a fresh session or on another machine where you've set up Astrolabe.

Use a session in the project to work on its code. From your notes folder, you can discuss any effort or plan new work; just tell the agent which project it's for.

## Add a project

Open an agent session in the project and ask:

> Add this project to Astrolabe as “my-app”.

The agent registers the repo so Astrolabe can connect it with your efforts. Its project note is for context you supply, such as your goals or project-specific preferences.

Keep conventions, build commands and implementation details in the repo's own files. Agents should check those files as they work; a project note can link to them.

### Track a project in Linear

If a project's work is tracked in Linear, add the team's key to the properties at the top of its note, `knowledge/repos/<name>.md`:

```yaml
linear: ROU
```

Agents starting in that project are then told to find or file the Linear issue before they file an effort, and to link it. An effort with no Linear issue says so when it loads.

## Update your preferences

Ask an agent in your notes folder to help update how you want it to work:

> Keep review comments short, and explain why a change matters. Add that to my preferences.

Your notes hold your working preferences, writing voice, project goals and useful facts about your machines. You can review and edit them as Markdown too. New sessions receive your updated preferences; tell an existing session when you want it to use a change immediately.

## Use another machine

Connect your notes to a private Git remote so Astrolabe can sync them between machines. An agent in your notes folder can help set that up and check that your latest work has synced.

On the other machine, follow [installation](install.md), choosing **existing notes**. Open your project and ask the agent to pick up the effort you want to continue.

[Installation](install.md) · [Troubleshooting](troubleshooting.md) · [Command reference](commands.md) · [Project overview](../README.md)
