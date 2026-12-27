# FreeBSD packaging

| File | What it is |
|---|---|
| `coxswain_index` | The rc.d script for the search helper, as the install script and the release archives ship it (`/usr/local/etc/rc.d/coxswain_index`) |
| `coxswain.desktop` | The desktop app's menu entry, in the desktop release archive |
| `update-port.sh`, `file-bugzilla.py` | The release workflow's port update and its Bugzilla filing ([below](#after-it-is-in-the-tree-automatic)) |
| `sysutils/coxswain/` | A port of the terminal app for the ports tree, ready to submit: `Makefile` (with the `SQL` option, on by default), `Makefile.crates`, `distinfo`, `pkg-descr`, `files/coxswain_index.in` |

The user-facing guide is [docs/systems/freebsd.md](../../docs/systems/freebsd.md).

## The port

`sysutils/coxswain` builds the terminal app with `USES=cargo` from the GitHub tag, and installs
`bin/coxswain`, `bin/cox`, `coxswain(1)` and the rc.d script `coxswain_index` (with `%%PREFIX%%`).
The desktop app is not in the port yet.

### Updating it for a release

In a FreeBSD VM with the quarterly ports tree (for example
`git clone --depth 1 -b 2026Q4 https://git.FreeBSD.org/ports.git /usr/ports`; with `main`,
`USES=cargo` wants a newer `lang/rust` than `pkg` has for days after each Rust bump and builds
Rust from source, for hours):

```sh
cp -R packaging/freebsd/sysutils/coxswain /usr/ports/sysutils/
cd /usr/ports/sysutils/coxswain
# set DISTVERSION in the Makefile, then:
rm -f Makefile.crates distinfo
make makesum              # the GitHub tarball's sum
make cargo-crates | grep -v '^===>' > Makefile.crates
make makesum              # every crate's sum into distinfo
make stage check-plist package
make clean && git -C /usr/ports add sysutils/coxswain && portlint -AC   # pkg install portlint
```

Copy `Makefile`, `Makefile.crates` and `distinfo` back here. `make cargo-crates` lists every
crate in `Cargo.lock`, the desktop app's and the git ones too: cargo needs them all to read
the workspace, though only the terminal app is built (`CARGO_BUILD_ARGS=--package coxswain`).
Oniguruma comes from `devel/oniguruma` (`LIB_DEPENDS`), as the ports framework wants.

### Submitting

The first submission is by hand, as a new port:

1. Make a diff against the ports tree: `git -C /usr/ports add sysutils/coxswain` and
   `git -C /usr/ports diff --staged > coxswain.diff`; add `sysutils/coxswain` to
   `sysutils/Makefile` (`SUBDIR += coxswain`, sorted) in the same diff.
2. File it at <https://bugs.freebsd.org/bugzilla/enter_bug.cgi?product=Ports%20%26%20Packages>,
   component *Individual Port(s)*, summary `[NEW PORT] sysutils/coxswain: Two-panel file manager
   for the terminal`, with the diff attached and a short description of the port (the owner keeps the
   prepared text locally).
3. A committer reviews it; answer in the PR. Once it is in the tree, updates are
   `sysutils/coxswain: Update to X.Y.Z` PRs with the diff and *maintainer-approval* set to `+`.

### After it is in the tree: automatic

For every release, the `freebsd-port` job in `release.yml` runs `update-port.sh` in a FreeBSD
14.5 VM: it sets `DISTVERSION`, regenerates `distinfo` and `Makefile.crates`, builds and checks
the package (`make stage check-plist package`, `portlint -AC`), and makes `port.diff` against
the port in the ports tree (`main`). The port and the diff are the run's `freebsd-port` artifact; copy
the three files back here in a pull request of our own. When that job fails, the *FreeBSD*
workflow started by hand with the tag (`gh workflow run freebsd.yml -f tag=vX.Y.Z`) builds the
same port and leaves it as its `freebsd-port-vX.Y.Z-<release>` artifacts, which `release-check.yml`
accepts too.

When a step fails, the job's error names it, with its exit code, its last lines and any process
the kernel killed for want of memory. What is fetched from far away (the ports tree, the
distfiles, the dependencies) is tried three times, a minute apart; the build once.

#### The rehearsal

The Saturday rehearsal runs the same `freebsd-port` job for the coming version. Its tag does not
exist yet, so the port's source is GitHub's archive of the rehearsal's commit
(`update-port.sh vX.Y.Z <commit>` sets `GH_TAGNAME` in the port's Makefile for this try only).
The crates come from crates.io as in a release: ours are not among them, as they are in the source.
A failure turns the rehearsal red, naming `freebsd-port`. Nothing is kept or filed.

It proves the build, the list of files, the package and `portlint` on FreeBSD 14.5, in the same
virtual machine. It cannot prove:

- the tag's own archive: it holds the same files, but has another name and folder, and so its sum
  in `distinfo` is first made by the release;
- the port against Sunday's ports tree, packages and mirrors, which move on (a new quarter's
  branch most of all);
- the update's filing in Bugzilla, and that its diff applies there.

The same try by hand, on 14.5 and 15.1, from any pushed commit:
`gh workflow run freebsd.yml --ref <branch> -f tag=vX.Y.Z -f commit=<full hash>`.

#### Filing the update

Then the `freebsd-bugzilla` job, a fresh one that builds nothing (the key never meets the VM's
build), takes that artifact and `file-bugzilla.py` files *sysutils/coxswain: Update to X.Y.Z* (product *Ports & Packages*,
component *Individual Port(s)*) with the diff attached, *maintainer-approval* set to `+`, and the
release's changelog row as the description. It does so only when both hold:

- the port is in the ports tree (until then the job leaves a notice),
- the repository secret `FREEBSD_BUGZILLA_KEY` is set (until then, a notice too), and
- the release is a minor one (X.Y.0). A patch release is filed only when it fixes a security
  hole: `gh variable set FREEBSD_FILE_PATCH --body vX.Y.Z`, then rerun the release run's
  *freebsd-bugzilla* job. Weekly patch updates would mostly reach users of the ports' quarterly
  branch only at the next quarter anyway, and would give the committer a PR a week.

The key: log in at <https://bugs.freebsd.org/bugzilla/> with the maintainer's account (the
`MAINTAINER` address), *Preferences → API Keys*, generate one with a description such as
"coxswain releases", and store it: `gh secret set FREEBSD_BUGZILLA_KEY`. Revoke it there when
it is no longer needed.

When the filing step failed on a fault of ours and the fix is merged, rerunning the job would run
the release's own script. File it with master's script instead:
`gh workflow run freebsd-bugzilla.yml -f tag=vX.Y.Z -f run=<id of the Release run>`, which takes
that run's *freebsd-port* artifact. Nothing is filed twice. Only a Release run of `master` on
the tag's commit, or a FreeBSD run started by hand on `master` (after the port's fix has
merged, never from a branch), is taken.
