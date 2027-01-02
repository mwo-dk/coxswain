---
name: watch-release
description: "Follows a Coxswain Release run (release.yml) or the Saturday rehearsal to its end: reruns GitHub's own faults, fixes ours by pull request and starts Release again by hand, then checks every channel itself (GitHub release files and sums, crates.io, Homebrew formula and cask, the FreeBSD port, WinGet after Monday). Use when a release pull request has merged, on Saturday after the 06:17 UTC rehearsal starts, when a Release run is red, or when asked to 'watch the release' or 'check the channels'."
---

# Watch a release to its end

CLAUDE.md's *Shipping* section is the rule; this is the order of steps. A green job is not
proof that a channel published: the run is watched to its end, then each channel is checked
itself. Comment on the milestone's tracking issue (`Tracking X.Y.Z`) at each step below:
run found, each failure and what was done, run ended, each channel checked.

## 1. Find the run

- **A release:** the push that merged the release pull request (`Release X.Y.Z`, branch
  `release/X.Y.Z`) starts it. `gh run list --workflow release.yml --branch master --limit 5`.
- **The rehearsal:** the scheduled run on Saturday, `event` `schedule`.
  `gh run list --workflow release.yml --event schedule --limit 3`. It runs only when
  `changelog.d/` has rows. GitHub starts scheduled runs late, often by hours: no run at 06:17 UTC
  is not a fault. Look again later before saying it did not start.
- **The release pull request** (Sunday, 06:17 UTC, `release-pr.yml`, also often late): it merges
  itself once its checks pass. Watch it like any pull request (`gh pr checks <n> --watch`).
  `release-pr.py` refuses with exit 3 while an earlier version is unreleased and exit 4 while
  the milestone has open issues: read the log, then close or move the issues, or finish that
  release first. The `--unreleased-ok` and `--open-issues-ok` overrides are the owner's
  decision only.

## 2. Watch it

`gh run watch <id> --exit-status`, or `gh run view <id>` now and then for a long run. The run
tests every system (CI, FreeBSD, NetBSD, OpenBSD, illumos, Termux, Flatpak, Nix), then makes a
draft, builds every platform, `verify` checks the draft against `packaging/release-assets.sh`,
`publish` makes the tag, and the channel jobs follow (`crates`, `taps`, `freebsd-port`,
`freebsd-bugzilla`, `aur`). A rehearsal runs `rehearse` instead of `publish`, and the same
`freebsd-port` job, building the port from the rehearsal's commit; then `discard` deletes its
draft and branch.

## 3. When a job fails

Read it first: `gh run view <id> --log-failed`. Then decide whose fault it is.

| Fault | What to do |
|-------|------------|
| GitHub's or a mirror's, in a release: a cancelled job, HTTP 5xx, a hung or failed download, a runner lost | `gh run rerun <id> --failed`, also after the draft (`boms`, a build job, `freebsd-start`, `macos-sign`, `crates-pack`, `verify`, `publish`): the draft stays, the jobs that passed are not run again, and `verify` fills the draft anew. The build jobs' files are kept for 3 days: later, rerun in full (`gh run rerun <id>`). When another Release run for the version has started since, go on from the newest: this one, rerun while that is under way or holds the draft, stops (`.github/newer-run.sh`), so that its older commit is not published. A newer run whose `draft` job is red with *Channels not updated* names the older run that published: `gh run rerun <that id> --failed` completes the channels. When `discard` says this run published the version, only `--failed`: a run in full only tests. |
| The same in a rehearsal | Before its draft (a test): `--failed`. After it (`boms`, a build job, `freebsd-start`, `macos-sign`, `crates-pack`, `verify`, `rehearse`, `freebsd-port`): in full, `gh run rerun <id>`, since `discard` has deleted its draft and branch. `freebsd-port` has no draft check and would build from the deleted branch, so never `--failed` there. |
| Ours: a test, a build, a script, a missing file, a channel job that still fails after its retries | Fix it in a pull request (reviewed, watched to merge, as any other). Then start Release by hand on `master`: `gh workflow run release.yml` (it replaces the failed run's draft). A rerun would build the old commit, and the fix's own push only tests. Once the version is published, such a run only tests: a channel that failed is finished on its own (next rows). For a rehearsal: `gh workflow run release.yml -f rehearsal=true`. |
| Ours, in `freebsd-port` (its error names the step of `update-port.sh`, its last lines and what the kernel killed) | In a rehearsal: fix it on a branch and try it there, `gh workflow run freebsd.yml --ref <branch> -f tag=vX.Y.Z -f commit=<full hash of a pushed commit>`, then a pull request and the rehearsal again. After publishing: fix it by pull request, then build the port by hand on `master` once the fix has merged: `gh workflow run freebsd.yml -f tag=vX.Y.Z` (14.5 and 15.1; a run from a branch is refused by the filing workflow). File it with `gh workflow run freebsd-bugzilla.yml -f tag=vX.Y.Z -f run=<that run's id>`. |
| Ours, in `crates` or `taps` (after publishing) | Rerun the job if the fault was outside the repository: `gh run rerun <id> --failed`. Else fix it by pull request and publish that channel by the job's own steps, with the owner's yes: no workflow does it alone. |
| Ours, in `freebsd-bugzilla` (the filing step) | Rerunning that job runs the release's old script. Fix `packaging/freebsd/file-bugzilla.py` by pull request, then `gh workflow run freebsd-bugzilla.yml -f tag=vX.Y.Z -f run=<Release run id>`. It never files twice. |
| A secret missing or refused (`preflight`: `CARGO_REGISTRY_TOKEN`, `TAP_TOKEN`; `release-pr.yml`: `RELEASE_PR_TOKEN`) | Nothing was published. Tell the owner which secret: only the owner sets secrets. |

Until the version is published, every later Release run and the nightly run go red naming it
(`.github/unreleased.sh`). That is expected; finishing the release clears it.

A workflow-only fix whose checks are not required (the virtual machines, Termux, Flatpak)
merges only after those checks have passed on it, not on auto-merge alone. A fix to BSD or
illumos code is tested in a VM first: `tools/vms/test-in.sh <system>` runs a checkout's tests in
one of the VMs kept in the folder `COXSWAIN_VMS` points to (`tools/vms/README.md`). A session
that cannot run VMs says so on the tracking issue and leaves that test to CI.

## 4. Check every channel

When the run has ended green, check each channel itself, for the version `X.Y.Z` in
`Cargo.toml` (tag `vX.Y.Z`). `release-check.yml` runs by itself when the Release run ends and
checks most of this; read its result too (`gh run list --workflow release-check.yml --limit 3`),
but check by hand as well.

1. **GitHub release.** `gh release view vX.Y.Z` is published, not a draft. Download the files
   into a scratch folder (`gh release download vX.Y.Z -D <dir>`) and run
   `packaging/release-assets.sh vX.Y.Z <dir>`: exactly the listed files, each installer and
   archive with its `.sha256`, one `SHA256SUMS` over all of them, each sum matching. Delete the
   folder after.
2. **crates.io.** All three crates at `X.Y.Z`: `coxswain-core`, `coxswain` and
   `coxswain-plugin`, e.g. `cargo search coxswain-plugin --limit 1` or
   `curl -s -A coxswain-release-check https://crates.io/api/v1/crates/<name> | jq -r .crate.max_version`
   (crates.io refuses a request without a user agent; `cargo search` reads the index, which
   can lag a few minutes).
3. **Homebrew.** In `mwo-dk/homebrew-coxswain`, both `Formula/coxswain.rb` and
   `Casks/coxswain-gui.rb` name `X.Y.Z`:
   `gh api repos/mwo-dk/homebrew-coxswain/contents/<file> -H "Accept: application/vnd.github.raw" | grep -E 'version|releases/download'`.
4. **FreeBSD port.** The run's `freebsd-port` job is green and its `freebsd-port` artifact is
   there (`gh run view <id>` lists artifacts). For a minor or major release (`X.Y.0`), the
   `freebsd-bugzilla` job's log has the line `Filed https://bugs.freebsd.org/bugzilla/show_bug.cgi?id=…`.
   Find the job's id with `gh run view <id> --json jobs -q '.jobs[] | "\(.databaseId) \(.name)"'`,
   then `gh run view <id> --job <job-id> --log | grep Filed`; open the bug and check it names
   `X.Y.Z`. Instead of that line, a notice:
   - a patch release: right, nothing is filed. A security fix is filed after
     `gh variable set FREEBSD_FILE_PATCH --body vX.Y.Z` and a rerun of that job;
   - `FREEBSD_BUGZILLA_KEY` is not set, or `sysutils/coxswain` is not in the ports tree yet:
     the owner files it by hand (`packaging/freebsd/README.md`). Say so.
5. **PyPI and npm** (the Python and JavaScript plugin kits). `packaging/kits-state.sh pypi X.Y.Z`
   and `packaging/kits-state.sh npm X.Y.Z` both print `published`. `absent` or `unproven`: that
   registry is not set up yet, which holds nothing; say so, and that it is the owner's to do
   (`packaging/README.md`, *PyPI and npm*). The `pypi` and `npm` jobs are green then too. Once it
   is set up, `gh run rerun --job <job-id>` of that job publishes the version.
6. **WinGet.** Not in the Release run. `winget.yml` runs on Mondays (06:00 UTC, often late) and
   files one pull request per package (`mwo-dk.Coxswain`, `mwo-dk.Coxswain.Terminal`) in
   `microsoft/winget-pkgs`. After it: `gh run list --workflow winget.yml --limit 1` is green and
   `packaging/winget-listed.sh mwo-dk.Coxswain X.Y.Z mwo-dk` and
   `packaging/winget-listed.sh mwo-dk.Coxswain.Terminal X.Y.Z mwo-dk` both exit 0 (1 is no,
   2 is GitHub not answering, never a no). Until Monday, say WinGet follows; `release-check.yml` fails a release left more than 8
   days without one.

Say a release is out only after steps 1 to 4 pass; WinGet may follow later. A rehearsal has
nothing to check here: its proof is a green run with `rehearse`, `freebsd-port` and `discard`
passed. `publish` and the other channel jobs are skipped in it; what it cannot prove of the port
is in `packaging/freebsd/README.md`, *The rehearsal*.

## 5. Close

The last comment on the tracking issue lists each channel and what was seen there, any reruns
and fixes with their pull requests, and what is next (WinGet on Monday, a Bugzilla update to
watch, a fix still open). Remove any scratch folder and worktree made for this.

## Run by a scheduled cloud agent

Scheduled agents (`.claude/scheduled/saturday.md`, `sunday.md`) run this skill with no machine
of ours: a fresh clone, `gh` through a token, no notes, no VMs, no display. They do steps 1 to 5
as written, with these limits:

- They cannot take pictures or run VMs. A fault that needs either is reported on the tracking
  issue and left; never guessed at.
- They fix a fault of ours only in a pull request (reviewed, watched to merge), never on
  `master`, and never use `--unreleased-ok` or `--open-issues-ok`.
- Secrets and the owner's decisions are reported, not worked around.
- The last comment on the tracking issue says what the run saw and what is next.

## Checks

- The run ended green, or its failure is fixed and a new run started and watched.
- No rerun with `--failed` of a rehearsal whose draft was made: `discard` has deleted it.
- Every channel checked by looking at it, not at its job's colour.
- No machine, host name, address or personal detail written in a comment or pull request.
