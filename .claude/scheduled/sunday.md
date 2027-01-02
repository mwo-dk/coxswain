# Scheduled agent: Sunday, the release

Schedule: Sunday, a few hours after 06:17 UTC (the release pull request is made then, often
late), e.g. 12:00 UTC. The prompt below is the whole task.

```
Work in this repository (mwo-dk/coxswain), a fresh clone. Read CLAUDE.md and AGENTS.md first and
follow them. Follow the skill .claude/skills/watch-release (including its section on scheduled
cloud agents): find the release pull request (release/X.Y.Z, made by release-pr.yml) and watch
it to merge; if release-pr.yml failed, read why and report it (exit 3 and 4 and missing secrets
are the owner's). Then watch the Release run its merge starts to its end, rerun GitHub's own
faults, fix faults of ours by pull request (a reviewer agent that did not write it reads it before auto-merge is
turned on; watch it to merge) and start Release by hand as the skill says (`gh workflow run release.yml`), and
check every channel by looking at it (GitHub release files and sums, crates.io, Homebrew, the
FreeBSD port, the plugin kits on PyPI and npm; WinGet follows on Monday). Say the release is out only after that. You cannot
take pictures or run virtual machines: report what needs them. Comment on the tracking issue
(Tracking X.Y.Z) at each step and end with what is next. Never name machines, hosts or
addresses. Never cancel a Release run, never publish by hand (crates, taps, tags), never use
--unreleased-ok or --open-issues-ok. Commits: plain messages, no
Co-Authored-By.
```
