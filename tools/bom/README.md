# Bills of materials and licence notices

`generate.sh` makes what every release carries (users' side:
[Licences and bills of materials](../../docs/reference/bills-of-materials.md)):

| File | Made from |
|---|---|
| `coxswain-terminal-<version>.sbom.cdx.json` | `cargo cyclonedx` for the `coxswain` crate, every target |
| `coxswain-desktop-<version>.sbom.cdx.json` | `cargo cyclonedx` for `coxswain-gui`, and `cyclonedx-npm` for `gui/` without dev dependencies |
| `coxswain-<version>.cbom.cdx.json` | `crypto.toml`, checked against `cargo metadata` and the source |
| `THIRD-PARTY-NOTICES.md` | `cargo about` (Rust), the npm packages' licence files, and the `[[bundled]]` entries of `licenses.toml` |

```sh
cargo install --locked cargo-cyclonedx@0.5.7 cargo-about@0.8.4
(cd gui && npm ci)
tools/bom/generate.sh [OUT_DIR]        # default target/bom
```

`cyclonedx-npm` runs through `npx` at the version pinned in `generate.sh`, so the frontend's
lockfile does not carry it. All output is CycloneDX 1.6 JSON (cargo-cyclonedx writes 1.5, and
`bom.py` lifts it). Timestamps are the commit's and serial numbers derive from the version, so a
commit always gives the same bytes.

## Where it runs

- **CI:** the *bills of materials* job of the Dependencies workflow (`audit.yml`), on every pull
  request, on `master` and weekly, so a failure shows before a release.
- **Release:** the `boms` job of `release.yml` makes the four files and hands them on as its
  `files-boms` artifact (it has no write token); the `verify` job uploads them to the draft
  release. The terminal archives and the desktop installers take `THIRD-PARTY-NOTICES.md` from
  that artifact;
  the installers bundle it through a `--config` override, so other builds need no such file.
  The release is published only once `boms` has passed.

## What it checks, and what to do when it fails

| Message | Do |
|---|---|
| `X is in the build but not in crypto.toml` | A dependency brought in a crate from `watch`. Find out what it is used for (`cargo tree -i X`) and add a `[[library]]`, with `[[asset]]`s for what Coxswain really uses |
| `crypto.toml describes X, which is no longer in the build` | Remove its `[[library]]`, and assets nothing else provides |
| `"…" is no longer in <file>` | The code moved: update the `found` pattern to a line that still shows the use |
| `npm licences: … is not on the allowed list` | Read the package's licence. If it is acceptable, add it to `[npm].also_allow` with the reason; if the package metadata is wrong, add an override keyed by name and version |
| `bom_check: problem: …` | Coxswain's own reader found something wrong in a generated file, such as a dangling reference. Names it does not know (BLAKE3, ZipCrypto) are reported but do not fail |

The npm packages under `plugins/` (the JavaScript plugin SDK and its sample, with `jco` and
`componentize-js`) are build tools for plugin authors: nothing of them is in a release, so they are
in no bill and not checked here. Their licences (2026-12): MIT, Apache-2.0, Apache-2.0 WITH
LLVM-exception, ISC, BSD-2-Clause, BSD-3-Clause, 0BSD and BlueOak-1.0.0 (`tar`, `minimatch` and
their kin, as `jco` pulls them).

`cargo deny` checks the Rust crates' licences on its own (`deny.toml`); `about.toml` accepts the
same list.

## Kept by hand

- **`crypto.toml`:** no scanner reads Rust's cryptography well enough yet. Each asset says what
  it is (CycloneDX `cryptoProperties`), why Coxswain uses it (`purpose`) and where (`found`,
  turned into file and line evidence). A protocol lists its cipher suites and the algorithms it
  uses.
- **`licenses.toml`:** components that come without a package manager (the draw.io viewer,
  Graphviz inside `@viz-js/viz`) and C code a crate compiles in under its own licence
  (Oniguruma, ring's), whose texts cargo-about does not report.
- **`licenses/EPL-1.0.txt`:** Graphviz's licence, which no package on disk carries; the SPDX
  text.

## Our container image

Coxswain ships no container image in a release, but it runs one of its own:
`ghcr.io/mwo-dk/coxswain-imagemagick` (`packaging/images/imagemagick`, built by
`.github/workflows/imagemagick-image.yml`), Alpine's ImageMagick 7 packages and their libraries,
unmodified, with Coxswain's `policy.xml`. Nothing in it is Coxswain's code but that policy file
(MIT). What it holds, by licence (Alpine 3.24, 2026-10):

| Licence | Packages |
|---|---|
| ImageMagick (Apache-2.0 style) | imagemagick |
| LGPL-3.0-or-later | libheif, libde265 |
| CDDL-1.0 OR LGPL-2.1-only | libraw |
| GPL-2.0-or-later | fftw (linked by ImageMagick) |
| LGPL-2.1-or-later | glib, fribidi, gettext, util-linux's libraries |
| Apache-2.0 | libjxl, highway, openssl |
| BSD-2-Clause, BSD-3-Clause | dav1d, libwebp, libbsd, pcre2, libjpeg-turbo (also IJG, Zlib) |
| MIT, X11, Zlib, libpng, libtiff, bzip2, FTL | musl, lcms2, libxml2, fontconfig, harfbuzz, libx11, zlib, libpng, tiff, bzip2, freetype |

The exact packages and versions of each build are in the image, `/lib/apk/db/installed`, with
their licences. Their source, as built, is Alpine's: the `APKBUILD`s at
<https://gitlab.alpinelinux.org/alpine/aports> (tag `v3.24.x`, `main/` and `community/`), with
the upstream archives they name, kept on Alpine's mirrors. The image's label
`org.opencontainers.image.licenses` names the same licences. A new Alpine release in the
Dockerfile's `FROM` line, or a package added, rechecks this table
(`apk list -I` in the build stage).

### DuckDB

`ghcr.io/mwo-dk/coxswain-duckdb` (`packaging/images/duckdb`, built by
`.github/workflows/duckdb-image.yml`) holds DuckDB's released command line for Linux with musl,
unchanged and checked by its digest, and the libraries it needs from Alpine, in an otherwise
empty image:

| Licence | What |
|---|---|
| MIT | DuckDB (`/licenses/duckdb`, its own `LICENSE` at the release's tag), musl |
| GPL-3.0-or-later WITH GCC-exception-3.1 | libstdc++, libgcc (Alpine's packages, unmodified) |

Alpine's packages, with their versions and licences, are listed in the image at
`/licenses/alpine-packages`; their source is Alpine's, as above. A new DuckDB release or Alpine
release in the Dockerfile rechecks this table.

## Known noise

cargo-about logs errors about GPL-2.0 while scanning `libdbus-sys`, which carries D-Bus's C
source. That source is built only with the crate's `vendored` feature, which Coxswain does not
use (the system's libdbus is linked), so nothing of it ships. `generate.sh` runs cargo-about with
`-L off` for that reason; its real failures still stop the script.
