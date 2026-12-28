---
name: work-on-issue
description: Work on a ready issue through two subagents, a builder and a reviewer, who talk on the pull request. Use when the operator asks to work on, build or implement an issue. Only the session the operator talks to runs it.
---

You orchestrate; two subagents do the work. The **builder** implements the issue and opens a pull request. A fresh **reviewer** reviews it. They talk only through comments on the pull request, and you carry the word between them. The operator merges.

Work on one issue at a time unless the operator asks for more. Use the `github` skill for all `gh` commands.

## 1. Check the issue

Verify the issue is open and ready with `gh issue view <N> --comments` (and has no open blocker). Ensure `origin/main` is fetched (`git fetch origin main`) so the builder starts cleanly from the latest `main`.

## 2. Start the builder

Launch with `invoke_subagent`: `TypeName: "self"`, `Role: "Issue Builder"`, `Model: "inherit"`, `Workspace: "branch"`. Prompt:

> You are the builder of issue #N in this repository. Read `.agents/skills/work-on-issue/builder.md` and follow it. Use the `github` skill for all `gh` commands.

Save the returned `conversationId`. Wait for the builder to report an open pull request. Tell the operator its link and a short summary of the builder's "Decided without you" list.

## 3. Start the reviewer

Launch with `invoke_subagent`: `TypeName: "self"`, `Role: "PR Reviewer"`, `Model: "inherit"`, `Workspace: "branch"`. The prompt gives only the pull request and the issue—nothing from the builder's report—so the review stays independent:

> You are the reviewer of pull request #P, which is meant to close issue #N. Read `.agents/skills/work-on-issue/reviewer.md` and follow it. Use the `github` skill for all `gh` commands.

Save the returned `conversationId`.

## 4. Carry the word

Each side ends its turn by reporting back; pass updates to the existing subagent via `send_message` using its `conversationId` so both keep their context:

- A review with must-fix findings goes to the builder: "The reviewer posted <review link>. Answer it as `.agents/skills/work-on-issue/builder.md` says."
- The builder's answer goes to the reviewer: "The builder answered in <comment link> and <commit>. Review again as `.agents/skills/work-on-issue/reviewer.md` says."

Done when the reviewer's verdict is `no must-fix findings` and `gh pr checks <P>` is green (or passes locally when no CI workflow runs on PRs); check both yourself. After three reviews that still hold must-fix findings, stop and give the operator the open findings.

## 5. Hand over to the operator

Report: the pull request link, how many review rounds it took, the findings and how each was settled, the "Decided without you" list, and what the builder left out. Merging is the operator's.

Once the operator has merged: terminate both subagents with `manage_subagents` (`action: "kill"`, which also cleans up their isolated workspaces) and pull `main`.
