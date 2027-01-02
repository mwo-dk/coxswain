# Package managers

`release.yml` publishes each release to these right after the GitHub
release in the same run; WinGet is the exception, filed once a week by `winget.yml` (below). Each step is tried again on a passing fault (`retry.sh`: an HTTP 5xx or
429, a lost blob; five tries, a longer wait each time); a channel that still fails turns the run
red with an error naming it. `CARGO_REGISTRY_TOKEN` and `TAP_TOKEN` are required: before
anything is published (and in the Saturday rehearsal) the *preflight* job checks that each is set
and accepted, `TAP_TOKEN` with write access to the tap, writing nothing; a missing or refused one
stops the release, its secret named. Whether a scoped crates.io token covers `publish-update` for
the three crates (and `publish-new` for one not on crates.io yet) shows only when they are published. Without any other channel's secret its job just
leaves a notice.

| Where | What | Secret |
|---|---|---|
| crates.io | `coxswain-core`, then `coxswain` (`cargo install coxswain`), then `coxswain-plugin` (the Rust plugin SDK, from `plugins/`) | `CARGO_REGISTRY_TOKEN` |
| WinGet | `mwo-dk.Coxswain` (desktop installer) and `mwo-dk.Coxswain.Terminal` (portable zip) in [microsoft/winget-pkgs](https://github.com/microsoft/winget-pkgs), as pull requests opened by Komac | `WINGET_TOKEN` |
| Homebrew | `coxswain` formula (terminal) and `coxswain-gui` cask (desktop: .dmg on macOS, AppImage on Linux) in [mwo-dk/homebrew-coxswain](https://github.com/mwo-dk/homebrew-coxswain) | `TAP_TOKEN` |
| PyPI | `coxswain-plugin`, the Python plugin kit (`plugins/sdk-python/`) | none: trusted publishing |
| npm | `coxswain-plugin`, the JavaScript plugin kit (`plugins/sdk-js/`) | none: trusted publishing |

The AUR packages in `aur/` are kept, but not published while AUR registration is closed.

The FreeBSD port in `freebsd/sysutils/coxswain` is submitted by hand for now; see
[freebsd/README.md](freebsd/README.md).

The Flatpak of the desktop app in `flatpak/` is built and tested by the *Flatpak* workflow and
not on Flathub; why, and what submitting it would take, is in [flatpak/SUBMIT.md](flatpak/SUBMIT.md).

The Nix flake (`flake.nix` at the root) builds from `nix/package.nix` and `nix/gui.nix`; the
packages for nixpkgs are in `nix/nixpkgs/`, submitted by hand: see [nix/SUBMIT.md](nix/SUBMIT.md).

The Termux recipe in `termux/coxswain/build.sh` is built and started in CI (`termux.yml`) and
submitted to termux-packages by hand; see [termux/SUBMIT.md](termux/SUBMIT.md). After that,
Termux's own bot follows our releases.

The recipes for illumos and pkgsrc are built in CI where that is cheap and submitted by hand:
[omnios/](omnios/SUBMIT.md) for omnios-extra (`omnios-extra.yml` builds it with their build
system on OmniOS, and its package installs on OpenIndiana too), and
[pkgsrc/](pkgsrc/SUBMIT.md) for pkgsrc-wip, which covers NetBSD and SmartOS (`pkgsrc.yml` builds
it on NetBSD; `pkgsrc/update.py` moves it to a new release).

The OpenBSD port in `openbsd/port/sysutils/coxswain`, for openbsd-wip and then ports@, is built
with the 7.9 ports tree by the *OpenBSD* workflow when started by hand
(`gh workflow run openbsd.yml`); see [openbsd/port/SUBMIT.md](openbsd/port/SUBMIT.md).

When a Release run ends, `release-check.yml` installs the release it published the way a user
does, from its published downloads and with the install scripts of its tag: `install-freebsd.sh`
on FreeBSD 14.5 and 15.1, `install-unix.sh` on NetBSD 10.1, OpenBSD 7.9 and OmniOS r151058, the
static musl archive and the `.deb` (with apt, started on a virtual display) on Linux x86-64 and
ARM64, `cargo install coxswain` in Termux, and the Mac self-test
([tools/selftest/macos.sh](../tools/selftest/README.md): both apps from the downloads, the
terminal app driven by keys) on Apple silicon and Intel, and on Windows, x64 and ARM, the installer and the
terminal app's zip, both apps started with Microsoft's C++ runtime moved aside
(`tools/selftest/windows.ps1`) and every DLL they import checked (`tools/windows-imports.py`). It checks the version each prints, the manual page
and the service file, the release's files against `release-assets.sh` and every checksum against
`SHA256SUMS`, and every channel: the three crates on crates.io, the version in the Homebrew formula and
cask, the plugin kits on PyPI and npm (a warning while a registry is not set up), for each package WinGet lists (`winget-listed.sh`) an open or merged winget-pkgs pull
request for a release no more than 8 days old or newer (WinGet is filed weekly), and the Release run's `freebsd-port` artifact. It runs after every Release
run, whatever its result (it finds nothing to check when the run published nothing), and by hand
(*Actions → Release check → Run workflow*, a tag or `latest`). Nothing waits for it: a red run
means a release that does not install or a channel without it, to be fixed at once.

`release-assets.sh` lists every file a release carries, job by job of `release.yml`'s build jobs
(one job per build), and a `.sha256` for each installer and archive (the `verify` job writes the
desktop installers' ones). A new build target gets a job of its own, its line there and a place in
`verify`'s and `discard`'s needs; the Release run's `verify` job refuses to publish a draft that
does not match the list exactly, or a job's files whose bytes differ from the hashes in its output.

`taps/generate.sh` writes the Homebrew formula and cask from a release's `SHA256SUMS`; the
Saturday rehearsal audits both (`brew audit`), and builds the
[FreeBSD port](freebsd/README.md#the-rehearsal).

`release-pr.py` makes the release pull request's changes; `release-pr.yml` runs it on Sundays. It
refuses (exit 3) while the version in `Cargo.toml` has no published release, so a failed release
is never bumped past; finish it first (fix, then `gh workflow run release.yml` on `master`), or
pass `--unreleased-ok` to skip it on purpose. It also refuses (exit 4, listing them) while the
new version's GitHub milestone (`X.Y.Z`) has open issues, those labelled `post-release` or titled
"After the release…" aside: a release is done when its milestone is empty. A new version with no
milestone of its own is held by every open milestone above the current version up to the next
minor, so a week of fixes only does not skip the planned minor's issues; a patch release between
Sundays gets a milestone of its own first. `--open-issues-ok`
releases anyway, the owner's decision only. Until then `.github/unreleased.sh` turns the
Release runs of later pushes and the nightly run red, naming the version.

**crates.io:** make a token at <https://crates.io/settings/tokens> with the
`publish-new` and `publish-update` scopes, then
`gh secret set CARGO_REGISTRY_TOKEN -R mwo-dk/coxswain`. A token limited to some crates must name
all three (`coxswain-core`, `coxswain-plugin`, `coxswain`); until a crate is first published only
`publish-new` (with no crate limit, or a pattern such as `coxswain*`) lets the release create it.

**WinGet:** the first version of each package was submitted by hand (microsoft/winget-pkgs
#446561 and #446560; `mwo-dk.Coxswain` again as #453867). While a package is not listed yet,
`winget.yml` moves its open New-Package pull request to the newest release in place (that
version's manifests instead of the old one's, and the title), so it keeps its place in the
moderators' queue, and its release notes link to that version; `release-check.yml` reports that package's lag, and fails once a release has waited more than 15 days (two weekly runs) without the pull request moved to it. It runs on Mondays at 06:00 UTC (and by hand: *Actions → WinGet → Run
workflow*) and files only the newest release, one pull request per package, then closes our
older open pull requests for that package with "Superseded by #N". WinGet's moderators review
every pull request by hand, and one per release (several a day at times) stalled them; so WinGet
may be up to a week behind the GitHub release. Make a classic token at <https://github.com/settings/tokens> with the
`public_repo` scope, from the account that owns the fork `mwo-dk/winget-pkgs`, then
`gh secret set WINGET_TOKEN -R mwo-dk/coxswain`. Every new package version is reviewed by
Microsoft before it is listed, usually within a day.

**Homebrew:** make a fine-grained token at <https://github.com/settings/personal-access-tokens>
limited to `mwo-dk/homebrew-coxswain`, with *Contents: read and write*, then
`gh secret set TAP_TOKEN -R mwo-dk/coxswain`.

**PyPI and npm** (the Python and JavaScript plugin kits, `coxswain-plugin` on both): `kits.sh` packs
them, CI builds both samples with the packed files (`plugins/kits-try.sh`), and the Release run's `pypi` and
`npm` jobs publish them after the GitHub release, by trusted publishing: the registry trusts the
repository `mwo-dk/coxswain`, the workflow file `release.yml` and the environment `pypi` or `npm`,
and no secret is stored. Renaming any of these breaks it. `kits-state.sh` says where each registry stands:

- `absent`, `unproven`: not set up. The release goes out without it, and *preflight*, the
  registry's job and `release-check.yml` each leave a warning. Nothing is red.
- `missing`: a release has published there before, and this version is not there: red.
- `published`: there. The job leaves it alone, so a rerun does no harm.

Set up once, by the owner:

- PyPI takes a *pending publisher* for a project that does not exist yet (*Your account →
  Publishing*); the first release makes the project. It does not reserve the name until then.
- npm adds a trusted publisher only to a package that exists, so its first version is published by
  hand: `npm login`, then `npm publish` of the file `kits.sh` packs. Then *the package → Settings →
  Trusted publishing*, with *npm publish* allowed. It expires unless a release publishes through it
  within 2 days, so add it just before a release, one whose version is not on npm; an expired one is deleted and
  added again. Last, *Publishing access → Require two-factor authentication and disallow tokens*.
- On GitHub, *Settings → Environments*: `pypi` and `npm`, each with *Deployment branches* limited
  to `master`, so no other branch's `release.yml` can publish.

A registry set up after a release: `gh run rerun --job <id>` of that run's `pypi` or `npm` job, within
30 days, publishes that version.

## Submitting by hand

The owner submits these, from their own accounts, in this order; each SUBMIT.md has the steps
and the copy-paste commands that move its recipe to a new release:

1. termux-packages: [termux/SUBMIT.md](termux/SUBMIT.md)
2. pkgsrc-wip: [pkgsrc/SUBMIT.md](pkgsrc/SUBMIT.md)
3. omnios-extra: [omnios/SUBMIT.md](omnios/SUBMIT.md)
4. openbsd-wip, then ports@openbsd.org: [openbsd/port/SUBMIT.md](openbsd/port/SUBMIT.md)
5. nixpkgs: [nix/SUBMIT.md](nix/SUBMIT.md)
