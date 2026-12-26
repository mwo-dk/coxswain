---
name: drill
description: "Runs Coxswain's Friday, Saturday or Sunday drill: a cold session on a machine that had no part in the week's work does a week's job from GitHub alone (Friday: finish one milestone issue; Saturday: watch the rehearsal; Sunday: run the release), works through a checklist, and files an issue for everything that was missing. Use when asked to 'run the drill', 'drill Friday/Saturday/Sunday', or to practise working from another machine."
---

# Drill: a week's work from a cold session

The drill proves that any session on any machine can carry on from GitHub alone (CLAUDE.md,
*Any session can carry on from GitHub alone*). It starts in a new session, on a machine that
has had no part in the week's work, with only a fresh clone and `gh` logged in. Nothing is copied over from the machine that did the week's work, and nobody fills a
gap by hand during the drill: a gap is what the drill is for.

## 1. Before you start

Write down, in the drill's notes (a comment you will post at the end):

- which drill: Friday, Saturday or Sunday;
- the date and the version in `Cargo.toml`;
- that the clone is fresh (`git clone`, no worktrees, no build cache from this week).

Do not name the machine, a host name, an address or anyone's private details anywhere.

## 2. The checklist: every drill

Tick each line or write what was missing.

- [ ] `CLAUDE.md` and `AGENTS.md` read; the skills in `.claude/skills/` found.
- [ ] `gh auth status` logged in, with rights to comment, assign, push a branch and open a
      pull request.
- [ ] The tools the work needs are there, or their absence is noted: Rust (`cargo`, `rustup`),
      Node and `npm` for the desktop app, `python3`, `uv`, `shellcheck`, `podman` for pictures,
      the test VMs (`tools/vms/`, in the folder `COXSWAIN_VMS` points to) for BSD or illumos
      code.
- [ ] `tools/notes-sync.sh status` runs: the notes are found and in sync, or `notes not set up`
      is recorded as missing (the drill still goes on from GitHub alone).
- [ ] The `resume` skill gives a report that matches GitHub: every open issue of the milestone,
      its owner, its last step and what is next. Anything it got wrong is missing.
- [ ] The tracking issue (`Tracking X.Y.Z`) exists and its last comment says what is next.

## 3. The day's task

### Friday: finish one issue

1. Run `resume`. Pick one open, unassigned issue of the milestone that is not risky and that
   fits in the day; take it (CLAUDE.md, *Take an issue before starting it*).
2. Do it end to end, as the rules say: worktree, change, tests, docs, changelog row, a review by
   an agent that did not write it, pull request, auto-merge, watched to merge, worktree and
   branch removed.
3. Comment on the issue at each step. Push the branch after each commit.

Done: the issue is closed by a merged pull request, and every step has its comment.

### Saturday: watch the rehearsal

1. Run `watch-release` on the 06:17 UTC rehearsal. GitHub starts it late. It rehearses only
   when `changelog.d/` has rows; a run by hand needs them too. With none, record "no rehearsal
   this week" as the result.
2. Fix what it finds by pull request, then rehearse again by hand
   (`gh workflow run release.yml -f rehearsal=true`) until it is green.

Done: a green rehearsal run, and every fix merged.

### Sunday: run the release

1. Watch the release pull request (`release-pr.yml`, 06:17 UTC, late) to merge.
2. Run `watch-release` on the Release run its merge starts, to its end, and check every
   channel as it says.

Done: the release is out on every channel `watch-release` checks; WinGet follows on Monday.

## 4. File what was missing

For each line that was missing, slow or needed a guess, open one issue:

- title: what was missing, in plain words (`Drill: <what>`), never a machine;
- body: which drill, which step, what happened, what would have made it work from GitHub alone;
- milestone: the current one, or the next when it cannot be done this week.

Then post one comment on the tracking issue and on the drills issue (#1033): the drill, the date, the
checklist with each line ticked or linked to its new issue, and whether the day's task was
done.

## Checks

- The drill started cold: fresh clone, no files from the week's machine.
- Every missing thing has an issue of its own, linked from the drill's comment.
- No machine, host name, address or private detail in any issue, comment or pull request.
- Everything the drill built or downloaded outside the repository is removed, or what is left
  is named with its place and size.
