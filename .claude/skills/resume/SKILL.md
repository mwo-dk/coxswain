---
name: resume
description: "Picks Coxswain's work back up from GitHub alone, in a new session on any machine: reads the current milestone, each open issue's last progress comment, the open pull requests and the pushed branches, reports the state, and carries on one agent per issue. Use at the start of a session that takes over from another, after a session ended or moved machines, or when asked to 'resume', 'carry on' or 'pick up where we left off'."
---

# Resume: carry on from GitHub alone

A session may end, or move to another machine, at any time (CLAUDE.md, *Any session can carry
on from GitHub alone*). Every agent comments on its issue at each step and pushes its branch
early, so GitHub holds the whole state. This skill reads it back and carries on. It needs only
a clone, `gh` logged in, and the rules in `CLAUDE.md`: no notes from another machine.

## 0. Notes

If the owner keeps the session's notes in a private repository, `tools/notes-sync.sh pull` first
(and `push` after each change to them). It reports `notes not set up` on a machine without them:
say so in the report and go on from GitHub alone; never copy notes over by hand.

## 1. Read the state

Run these from the root of a clone, after `git fetch --prune origin`.

1. **The version and the milestone.** The version is `version` under `[workspace.package]` in
   `Cargo.toml`. The work under way is the lowest open milestone by version number: the
   version's own when it has no GitHub release yet (`gh release view vX.Y.Z` fails), else the
   lowest above it. List them with
   `gh api 'repos/:owner/:repo/milestones?state=open&per_page=100' -q '.[] | "\(.title) \(.open_issues)"' | sort -V`.
2. **The tracking issue.**
   `gh issue list --milestone <X.Y.Z> --state open --search "Tracking X.Y.Z in:title"`.
   Read its last comments: the last handoff says what was under way and what is next.
3. **Each open issue of the milestone.**
   `gh issue list --milestone <X.Y.Z> --state open --json number,title,assignees,labels`.
   For each, read its last comment (`gh issue view <n> --comments`) and note:
   - assigned or not, and to whom;
   - the last step named (started, tests pass, review findings, pushed, merged) and the
     branch or pull request it names;
   - what the last comment says is next.
4. **Open pull requests.** `gh pr list --state open --json number,title,headRefName,isDraft,autoMergeRequest`
   and, for each, `gh pr checks <n>`: green, red (which check), or running.
5. **Pushed branches without a pull request.**
   `git branch -r --no-merged origin/master`, less the pull requests' branches. A branch with
   commits newer than its issue's last comment holds work nobody has reported yet: read
   `git log origin/master..origin/<branch>`.
6. **Runs that need watching.** `gh run list --branch master --limit 10` and
   `gh run list --workflow release.yml --limit 5`. A red one comes first (CLAUDE.md: fix a red
   nightly or master like a red master). A Release run under way or failed goes to the
   `watch-release` skill.

## 2. Report

Before any work, give the owner one table: issue, title, owner, last step, branch or pull
request, checks, next step. Below it: red runs, branches with unreported work, and anything
that does not add up (an issue says *merged* but is open, a pull request names no issue, a
branch whose issue is closed). Say what you will pick up, and post the same summary as a
comment on the tracking issue, opening it first if there is none (title `Tracking X.Y.Z`,
label `post-release`, in the milestone).

## 3. Carry on

One agent per issue, never two on one. For each issue in the report:

| State | What to do |
|-------|------------|
| Open pull request, checks red | Read `gh run view <id> --log-failed`, fix on its branch, push, watch to merge. |
| Open pull request, checks green, no review comment | Run the review CLAUDE.md asks for (Sonnet, or Fable for the risky areas), fix or answer, then `gh pr merge --auto --squash`. |
| Open pull request, auto-merge on, running | Watch it (`gh pr checks <n> --watch`) to merge. |
| Pushed branch, no pull request | Check out the branch in a worktree (`git worktree add .worktrees/<topic> <branch>`), read the issue's last comment, carry on from there. |
| Assigned, no branch, no comment for a day or more | Ask the owner before taking it over: it belongs to its assignee. |
| Not assigned | Take it the way CLAUDE.md says (*Take an issue before starting it*). |

Each agent's brief names the issue, the branch, the last comment and the rules it must follow:
comment at each step, push early, a fake home for any run of the apps, clean up after merge.

Every agent comments on its issue as it goes. When the session must stop, the last thing it
does is one handoff comment on the tracking issue: what is merged, what is under way and where,
and what is next.

## Checks

- Every open issue of the milestone is in the report, none left out.
- No issue is worked on by two agents, and none belonging to someone else is taken unasked.
- The tracking issue has a comment from this session, and the last one says what is next.
