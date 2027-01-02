[← README](../../README.md) · [Docs index](../README.md) · [Reference](README.md)

# Security: dependencies, advisories and updates

Coxswain is built from about 750 Rust crates and 200 npm packages. This page says how they are
chosen, how they are kept current, what happens when one of them gets a security advisory, and
how to report a problem in Coxswain itself. What Coxswain sends over the network is on
[Privacy](privacy.md); the update check of the app itself is on [Update checks](updates.md).

## Contents

- [What is checked, and when](#what-is-checked-and-when)
- [How dependencies are chosen](#how-dependencies-are-chosen)
- [How updates arrive](#how-updates-arrive)
- [The bundled viewers](#the-bundled-viewers)
- [The release pipeline](#the-release-pipeline)
- [What each release says it is made of](#what-each-release-says-it-is-made-of)
- [Checking a download](#checking-a-download)
- [Reporting a problem](#reporting-a-problem)
- [Questions](#questions)

## What is checked, and when

| Check | Tool | When |
|---|---|---|
| Known vulnerabilities in Rust crates, unmaintained crates | `cargo deny check advisories` against the [RustSec database](https://rustsec.org) | Every pull request that changes a dependency, every change on `master`, and every Monday |
| Licences of every crate | `cargo deny check licenses`, allow list in `deny.toml` | Same |
| Crates from unknown registries or git | `cargo deny check sources` | Same |
| Known vulnerabilities in npm packages | `npm audit`, high and critical, in `gui/` and `plugins/` | Same |
| Builds and tests on Linux, macOS and Windows, and the static musl build | `cargo test`, `cargo clippy`, `svelte-check`, Vite | Every pull request, and every push to `master` as part of its Release run |
| The same on Linux and Windows on ARM | The same | Every push to `master` as part of its Release run, and every release |
| The other systems: FreeBSD, NetBSD, OpenBSD and illumos in virtual machines, Termux, Flatpak, Nix | Each system's own workflow | A pull request that changes what goes into it, every night when `master` changed, and every release |

The weekly run matters: an advisory published after the last change would otherwise go unseen
until someone touched the code. A failing check blocks the pull request; a failing weekly run
shows on the Actions page and is fixed in the next release.

Three warnings are accepted and listed in `deny.toml` with the reason: crates that are
unmaintained but only used inside build-time macros or font parsing. Each is reviewed when its
parent (candle, tauri, pdf-extract) moves.

## How dependencies are chosen

- **Pure Rust where it exists.** The terminal app ships as a static musl binary, so anything
  compiled from C has to build for musl too. Compression (zlib-rs, bzip2, xz, zstd, 7z, AES) and
  TLS (rustls) are pure Rust; SQLite and Oniguruma are the C libraries left, with DuckDB's C++
  for [SQL over Parquet, CSV, Excel and SQLite](../previews/sql.md), all built from bundled sources, never taken
  from the system. The release builds' copy of DuckDB leaves out its HTTP client and its installer of extensions (a build from crates.io with `--features sql` has them, held off by its settings). DuckDB runs each query in a process of its own, the app started again, with its memory held by the system, so a crash or a runaway query there never ends the app ([What a query can reach](../previews/sql.md#what-a-query-can-reach)).
- **Default features off where they pull in code Coxswain does not use.** The terminal app
  takes only the widgets it draws from ratatui.
- **One version of a crate where the choice is ours.** Transitive duplicates (two `sha2`, two
  `nom`) are tolerated when the crates that pull them have not moved yet.
- **Licences:** MIT, Apache-2.0, BSD, ISC, Zlib, MPL-2.0 and the like. Nothing under GPL or
  LGPL, which could not be distributed with Coxswain's MIT licence. `deny.toml` holds the list;
  a new licence fails the check until someone reads it.
- **Nothing phones home.** A dependency that would send anything on its own is not taken. See
  [Privacy](privacy.md).

## How updates arrive

- **Dependabot** opens a pull request every Monday for the Cargo workspace, for the frontend
  under `gui/` and for the GitHub Actions the builds use. Minor and patch updates come grouped
  as one pull request per ecosystem; a major update comes on its own, so the migration can be
  looked at.
- Every pull request runs the full CI, so an update that breaks a build or a test does not
  merge.
- A release follows the version in `Cargo.toml`: dependency updates that matter to users get a
  row under *Unreleased* in the [changelog](../changelog.md), which the next release carries into
  its own row, so the release notes say what moved.
- The GitHub Actions the builds run are pinned to a commit, with the version in a comment, so
  a tag moved under a published action cannot change what the release pipeline runs.

## The bundled viewers

Three renderers are not npm packages but files kept in the repository:

| Viewer | Where | Version | Notes |
|---|---|---|---|
| draw.io viewer | `gui/public/vendor/drawio/` | tag `v32.0.2` of [jgraph/drawio](https://github.com/jgraph/drawio), the file's SHA-256 checked | Every path it would take from diagrams.net (shape libraries, styles, the image proxy, maths) is pointed at a local folder that does not exist, so it fetches nothing. Diagrams that use draw.io's extra shape libraries show those shapes as plain boxes. Made by `gui/drawio/build.mjs`: unmodified but for its copy of DOMPurify, which cleans the labels and is replaced by the version the app itself uses, so that a fix there reaches both (a test fails when the two differ). |
| Netron | `gui/public/vendor/netron/` | tag `v9.3.2` of [lutzroeder/netron](https://github.com/lutzroeder/netron), its source archive's SHA-256 checked | Made by `gui/netron/build.mjs`: Netron's view and its ONNX, TensorFlow Lite, Core ML and Keras readers, unmodified, bundled with Coxswain's own host in place of Netron's browser host; its telemetry class is cut out, and its Python, pickle and other readers are left out (the build fails if the PyTorch or pickle readers or the telemetry end up in it). It runs in a frame sandboxed to scripts, with no origin and a policy that allows no connection ([Neural network models](../previews/neural-networks.md#safety)). |

Each is updated by hand (draw.io and Netron by changing the version and SHA-256 in their `build.mjs` and running it); the README next to each says the tag it came from.

## The release pipeline

- **Never a partial release.** One *Release* run per push to this repository's `master` (or by
  hand from `master`). When the version in `Cargo.toml` has no release yet, it runs CI and every
  system's workflow (FreeBSD, NetBSD, OpenBSD, illumos, Termux, Flatpak, Nix) as parts of
  itself, and only when all of them pass does it make a draft and build every platform. A pull
  request, also one from a fork whose branch is named `master`, never starts one; a push without
  a new version runs only the tests its pull request ran, and every system is tested again each
  night that `master` changed.
- **A rehearsal the day before.** On Saturdays, when changes wait for Sunday's release, the
  Release run builds that release in full from a branch of its own: every file, checked against
  the list below, the crates packaged and built as crates.io would, the Homebrew formula and cask
  audited, the FreeBSD port built. It publishes nothing, makes no tag, and deletes its draft and branch.
- **Every file, or none.** Before publishing, the `verify` job checks the draft against the full
  list of files the build jobs make (`packaging/release-assets.sh`: every desktop installer
  for each system and processor, every terminal archive, the FreeBSD and OpenBSD desktop
  archives, the bills of materials and the licence notices), every installer's and archive's
  `.sha256` against the file, and one `SHA256SUMS` naming every file. Any gap fails the run with an error naming
  what is missing, and the draft stays unpublished, seen only by those who may write to the
  repository, until a second try completes it or the next run for that version replaces it. Two commits with the same version never release it twice: the draft says which run
  makes it, and a newer run stops that one and replaces its draft, unless the version is out. An
  older run started again while a newer one is to release the version stops.
- **Every channel.** After publishing, crates.io, the Homebrew tap, the FreeBSD port and the
  plugin kits on PyPI and npm are updated (WinGet once a week, with the newest release, by `winget.yml`), each step tried again on a passing fault (an HTTP 5xx or 429, a lost blob), up to
  five times with a longer wait each time. A channel that still fails turns the run red with an
  error naming it.
- **No stored token for PyPI and npm.** Each trusts `release.yml` and one GitHub environment
  (`pypi`, `npm`) for a token that lives minutes; the jobs that build programs are not in those environments.
- Every workflow's token reads only; the release jobs that make the draft, upload to it, publish
  it or delete it may write, nothing else. No checkout keeps the token in `.git/config`, so a build script or a
  package being installed cannot pick it up.
- The version is read from `Cargo.toml` and must be `X.Y.Z`; values from the run go into scripts
  as environment variables, never pasted into the script's text.
- When the Release run ends, `release-check.yml` installs the release from its own downloads on
  every system it has an install script or package for, checks its files against the same list
  and its checksums against `SHA256SUMS`, and checks each channel for the version: crates.io,
  the Homebrew formula and cask, the plugin kits on PyPI and npm, a WinGet pull request for each listed package within its week,
  the FreeBSD port artifact ([packaging/README.md](../../packaging/README.md)).
- The release build of the desktop app has no web inspector (Tauri's `devtools` is off), so no
  page a file rendered can be opened in one.

## What each release says it is made of

Every release carries an SBOM for each app, a CBOM of the cryptography they use, and the
licence text of every component; see [Licences and bills of materials](bills-of-materials.md).

## Checking a download

Every terminal build on the [releases page](https://github.com/mwo-dk/coxswain/releases) comes
with a `.sha256` file:

```sh
sha256sum -c coxswain-terminal-vX.Y.Z-x86_64-unknown-linux-musl.tar.gz.sha256
```

Since 1.27.4 every release also carries one `SHA256SUMS` over all its downloads, the desktop
installers included (`sha256sum -c --ignore-missing SHA256SUMS`), and a signed build
provenance from GitHub, which says which commit and workflow built each file:

```sh
gh attestation verify Coxswain_1.27.4_amd64.AppImage --repo mwo-dk/coxswain
```

The desktop builds come from the same pipeline (the Tauri bundler); the crates.io and
Homebrew packages (and the AUR's, once they are there) are generated from the same tag by the same workflow, see
[Install](../../install/INSTALL.md).

## Reporting a problem

A security problem in Coxswain itself: use GitHub's private
[security advisory](https://github.com/mwo-dk/coxswain/security/advisories/new) form on the
repository, so the fix can ship before the details are public. Anything else: an
[issue](https://github.com/mwo-dk/coxswain/issues).

## Questions

#### Why does `cargo audit` or `cargo deny` still name a crate?

Those three warnings are the accepted ones above, each with its reason in `deny.toml`. A new one
fails CI and is fixed, or added there with a reason, in the next pull request.

#### Why not take every new major version at once?

Majors come one at a time so their migration can be read. Minors and patches arrive grouped,
weekly. The aim is no legacy: a major that is safe to take is taken in the same week.

#### Why is the `tokenizers` crate not on its latest version?

The `candle` crates (search by meaning) ask for it, and one copy is better than two. It moves
with candle.

#### Does the draw.io viewer talk to diagrams.net?

No. Its paths are set to a local folder before it loads, so a diagram is drawn from what is in
the file. Shapes from draw.io's downloadable libraries show as boxes; see [Diagrams](../previews/diagrams.md).

#### Can I check the dependency tree myself?

`cargo deny check` in a checkout, with `cargo install cargo-deny --locked`, and `npm audit` in
`gui/` and `plugins/`. `cargo tree -d` lists duplicate crates; `cargo tree -e normal -f "{p} {f}"` the features
each one is built with.

---
[← Previous: Disk use](disk-use.md) · [Next: Licences and bills of materials →](bills-of-materials.md)
