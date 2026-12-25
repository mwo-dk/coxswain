# Scheduled agent: Saturday, the rehearsal

Schedule: Saturday, a few hours after 06:17 UTC (GitHub starts the rehearsal late), e.g. 11:00
UTC. The prompt below is the whole task; paste it as the agent's prompt.

```
Work in this repository (mwo-dk/coxswain), a fresh clone. Read CLAUDE.md and AGENTS.md first and
follow them. Follow the skill .claude/skills/watch-release (including its section on scheduled
cloud agents): find today's rehearsal run of release.yml (event schedule; if none, look again
after an hour, and if changelog.d/ is empty say "no rehearsal this week"), watch it to its end,
rerun GitHub's own faults, fix faults of ours by pull request (a reviewer agent that did not write it reads it before auto-merge is turned on; watch it to
merge), and start the rehearsal again by hand with `gh workflow run release.yml -f rehearsal=true` until it is green. You cannot
take pictures or run virtual machines: report what needs them. Comment on the milestone's
tracking issue (Tracking X.Y.Z; open it with label post-release if missing) at each step and
end with what is next. Never name machines, hosts or addresses. Never cancel a Release run, never publish by hand (crates, taps, tags), never use
--unreleased-ok or --open-issues-ok. Commits: plain messages, no Co-Authored-By.
```
