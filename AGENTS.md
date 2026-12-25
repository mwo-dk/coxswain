# Working on Coxswain

All rules for this repository are in [CLAUDE.md](CLAUDE.md), in this folder. Read it first and follow it: they hold for every worker, whichever tool runs it.

Comment on your issue at each step and push your branch early and often (CLAUDE.md, *Any session can carry on from GitHub alone*), so another session can take over at any time.

The steps for recurring work are written down as skills in [.claude/skills/](.claude/skills/), one folder each with a `SKILL.md`. A worker without skill support reads that file and follows it:

- `resume`: pick the milestone's work back up from GitHub alone.
- `watch-release`: follow a Release run or the Saturday rehearsal to its end, fix what fails, check every channel.
- `drill`: run the Friday, Saturday or Sunday drill from a cold session and file what was missing.
- `scheduled`: not a skill: `.claude/scheduled/` holds the prompts of the scheduled cloud agents (Saturday rehearsal, Sunday release).
- `bin`: model-check the bin protocol before and after a change to it.
