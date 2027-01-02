[← README](../../README.md) · [Docs index](../README.md) · [The preview pane](README.md)

# Cryptography bills of materials

A CycloneDX **CBOM** (Cryptography Bill of Materials) lists the cryptography an application
uses: algorithms, keys, certificates and protocols, and where in the code each one is found.
Scanners such as [CBOMkit](https://github.com/cbomkit/cbomkit) write them. Coxswain shows one
as a readable picture instead of a few thousand lines of JSON: which cryptography is weak,
where it is, and what changed since the last scan. Both apps have it.

![A CBOM of Keycloak in the preview pane: the rated tree by source file, and the reason for the top rating](../screenshots/gui-cbom.png)
![The same CBOM as a sunburst](../screenshots/gui-cbom-sunburst.png)
![The terminal app's BOM view, comparing the scan with last month's](../screenshots/tui-cbom.png)
![The terminal app's sunburst, drawn with half blocks](../screenshots/tui-cbom-sunburst.png)

- [Using it](#using-it)
- [What the colours mean](#what-the-colours-mean)
- [Where ratings come from](#where-ratings-come-from)
- [Comparing two scans](#comparing-two-scans)
- [Files it reads](#files-it-reads)
- [Safety and speed](#safety-and-speed)
- [Settings and config.toml](#settings-and-configtoml)
- [Questions](#questions)

## Using it

Both apps show a BOM in the same parts ([previews in blocks](blocks.md)): the desktop app in the
preview pane, the terminal app full screen on **F3**. **Tab** moves between the parts and the one
with the focus is outlined; the arrows move inside it, **Enter** picks.

- **The rating buttons**, one per rating the BOM has, each with its count (*Disallowed 3*), keep
  only what has the ratings that are on (a ✓ before the label). Their keys are **1** to **7**:
  broken, disallowed, deprecated, unknown, acceptable, quantum-safe, not rated.
- **The kind and family buttons**, one per kind (algorithms, certificates, protocols, keys,
  components) and per family (signature, asymmetric, key exchange, symmetric, hash, MAC) the
  BOM has, each with its count (*Certificates 4*), keep only what is of the kinds and families
  that are on (a ✓ before the label); turn on as many as you like. **Tab** to their row, then
  the arrows and **Enter**, or a click.
- **The filter buttons:** **f** asks for a search over names, OIDs and source paths, **h**
  switches between **Dim** (grey out what does not match and keep the tree) and **Hide** (only
  the matches and what they sit in), **0** clears them all. **c** compares with an older version
  ([Comparing two scans](#comparing-two-scans)); **z** zooms the sunburst out.
- **Group by** chooses how the tree is laid out, when the BOM allows more than one: by
  **dependencies** (components and what they contain, depend on and provide), by **source
  files** (the best view of scanner output, which has no components) or by **kind**. ← and →
  (or a click) change it.
- **Tree** and **Sunburst** are two tabs; ← and → on the tabs (or a click) switch them, and the
  next BOM you open shows the one you chose.
  - **The tree** opens at its first two levels (only the first when that would make a long
    list). → opens a row, ← closes it or goes to its parent; each row has its rating's dot and
    word (a folder's, file's or component's is the worst beneath it) and the file it is first
    found in. Chains of folders with a single child are folded
    into one row. Keys a scanner named by a random ID (`secret-key@8ddfc05a-…`) are shown by what
    they are: *Secret key for HMAC-SHA256*. The details follow the cursor (a click in the
    desktop app): below the tree, or beside it when the view is wide (the window, a desktop pane
    640 pixels wide or more, a terminal of 100 columns or more). **Enter** (a double click) shows the file the asset is found in, in the panel;
    on a row found in no file next to the BOM it opens the row.
  - **The sunburst** draws the tree as rings: the item in the middle, its children around it,
    an arc's width in proportion to the assets under it. The arrows step through the arcs, ring
    by ring (the desktop app frames the arc, and shows its name, rating and number of assets on the line
    below, or as you point at it); **Enter** or a click picks one, shows its details, zooms into it and opens the tree to
    it. Arcs too thin to see are merged into one, *12 more*; picking it zooms into what they sit
    in (around the middle there is nothing further to zoom into: use the tree). **z** (*Zoom out*)
    goes back out one ring, and *Zoomed into* above the picture goes back to any ring between it
    and the root. Filters apply here too: what does not match is faint.
- **Details** says why the row under the cursor has its rating (*RSA (2048-bit key): Acceptable*, with
  the rule's source), what the catalogue advises for anything that is not green, and every place
  the asset is found (with the API call, when the scanner recorded it); each place next to the
  BOM is a link (**Enter** on its line, or a click) that shows that file in the panel. The application's
  details also say which profile rates it and list the file's problems. Above them, **Show the
  file** (**v**) shows the file the asset is found in, in the panel, and a button for each asset a
  reason names (*→ DSA*) picks that asset and opens the tree to it. **As in the file** shows the
  entry's JSON.
- Buttons whose use is not plain from their label say it: a tooltip in the desktop app, the
  status line when the button has the cursor in the terminal app, and F1's *This preview*.
- **⤢** at the top of the desktop app's preview pane opens the same view in a window.
- **F3** in the terminal app (the **Source** switch in the desktop app) shows the BOM's source,
  as F3 does on any file; **Esc** comes back. **Esc** closes the terminal app's view.
- Every button is also in **Shift+F10** and **F9** while the BOM has the focus, and **F1** lists
  them with their keys under *This preview*.

With the module *Cryptography bills of materials* off (Settings →
[Modules](../customise/modules.md)) a BOM is shown as text.

The terminal sunburst is drawn with half blocks (`▀`): each character cell holds two pixels, so
it shows the shape of the BOM, not its detail.

## What the colours mean

| Rating | Colour | Meaning |
|---|---|---|
| Quantum-safe | Green, ringed | Approved, and not vulnerable to a quantum computer (ML-KEM, ML-DSA, SLH-DSA, LMS/XMSS) |
| Acceptable | Green | Approved now |
| Unknown | Grey | Not an algorithm the catalogue knows, or a parameter the rating needs is missing (RSA without a key size could be RSA-1024). **Never green** |
| Deprecated | Yellow | Allowed, but on the way out (SHA-1, a certificate that expires within 90 days) |
| Disallowed | Red | Not permitted by the profile (DSA, 3DES, an expired certificate) |
| Broken | Red | Practically broken (MD5, DES, RC4, RSA-1024) |
| Not rated | Hollow | Padding, key derivation, random number generators and hybrid combiners: nothing to rate on their own |

The colours are the same in every theme, and the rating is always also written out, so colour
is never the only signal. A component, folder or file shows the worst rating beneath it, and
its details name the asset responsible.

## Where ratings come from

Ratings come from the policy catalogue of cipherscape, a browser CBOM visualizer by the same
author: 19 algorithm families with rules per profile and
year, each citing its source (NIST SP 800-131A, SP 800-57, IR 8547, FIPS 186-5 and 203–205).
Coxswain rates with the **NIST profile for the current year**.

> The catalogue is an **unreviewed seed**. The view says so under the tree. A rating is a
> hint, not an audit.

- **Which algorithm is it?** Scanner output is messy: OIDs are often copied wrongly. The OID,
  the `algorithmFamily` and the name each vote, and the majority wins; on a tie the name wins.
  An outvoted OID is listed under the file's problems. A composite such as `SHA512withRSA` is
  rated as its worst part.
- **Parameters** come from the name (`AES128`, `RSA-2048`, `EC-secp384r1`), the OID, the
  `parameterSetIdentifier` and the curve. Where one is missing and a rule needs it, the rating
  is *unknown*, never a guess.
- **Keys** are rated by their own size through their algorithm, or take their algorithm's
  rating. **Certificates** by what they are signed with, their key and their expiry date.
  **Protocols** by their cipher suites' algorithms.

## Comparing two scans

Put the older scan of the same application under the cursor in the other pane (panel) and
press **Compare** (**c**): it compares at once. With no file there (the desktop app in one
pane, a folder or this BOM under the other cursor), a box asks for the older scan; **Enter**
compares, **Esc** does not. To compare with another file, stop the compare (**c** again), move
the other cursor and press **c**. A line then shows **new risks** (assets that came in not green, or got worse),
**fixed** (risks that went away), and how many were added, rated worse, rated better and
removed. Below it, buttons keep only the new risks (**x**), the added, the worse or the better
ones; rows get a mark (＋ added, ▲ worse, ▼ better). **Removed** (**r**) lists the removed
assets in the details, since they have no row. **Stop comparing** (**c**) ends it.

Scanners make up new IDs on every run, so assets are matched by **what they are and where they
sit**, never by `bom-ref`: an algorithm with its parameters, a key by its type, size and
algorithm, a certificate by subject and issuer, each at the nearest folder, file or component
above it. A renewed certificate therefore counts as rated better, not as removed and added.

## Files it reads

- **Recognised by name** (`*.cdx.json`, `*.cdx.xml`, `*.cbom.json`, `bom.json`, `bom.xml`) or,
  for any other `.json` or `.xml` file, by CycloneDX's marks in its first 8 KB.
- **CycloneDX 1.6 and 1.7**, JSON and XML. Other versions load with a warning.
- **Lenient:** dangling references, duplicate or missing `bom-ref`s and names nothing knows
  are listed as the file's problems, and the rest still shows. Only a file that is not
  CycloneDX, is not valid JSON or XML, or declares a DOCTYPE is refused.
- **A CycloneDX file with no cryptography** (a plain SBOM) opens too, with its components; views
  for software BOMs are to come.

## Safety and speed

- The file is only read, and nothing leaves the machine. XML with a DOCTYPE is refused, which
  rules out entity expansion and external entities, and no entity is ever looked up.
- Up to 64 MB, read once when it opens. A 50,000-node BOM (25 MB) is read and rated in about
  0.4 s. The tree is fetched a screen at a time (at most 1,000 rows a call), so a folder of
  100,000 assets scrolls without a wait. The sunburst merges arcs thinner than half a degree
  into one; at most 1,500 arcs can be picked, the inner rings first.
- An entry's JSON shows its first 64 KB, the file's problems their first 200, a compare's
  removed assets their first 500.
- A file named in the BOM counts as *next to this BOM* only inside the BOM's folder: a path
  that climbs out of it is never followed. A file only in the cloud is not read for a compare.

## Settings and config.toml

| Where | Key | Default | Does |
|---|---|---|---|
| Settings → *Modules* → *Cryptography bills of materials* (both apps) | `[modules] off` without `"bom"` | On | BOMs are shown rated (**F3**, the preview); off, as text like any file. It was `bom_viewer` before modules ([The older switches](../customise/modules.md#the-older-switches)) |

The preview pane's **Tree / Source** switch remembers your choice. See also
[Configuration: every key](../reference/configuration.md#modules).

## Questions

#### Why is an RSA key or an elliptic curve "Unknown", when RSA is fine?

Because the rating depends on a parameter the BOM does not give. RSA-1024 is broken and
RSA-2048 acceptable, so RSA without a key size cannot be rated honestly, and it is never
guessed. The details box says what is missing: *RSA: unknown without the key size*. Scanners
often know it; a newer CBOMkit or a scan with more context may fill it in.

#### Why is a whole folder red when almost everything in it is green?

A folder, file or component shows the **worst** rating beneath it, so one DSA key turns its
folder, its parents and the root red. Put the cursor on the folder: its details say *The worst
below it is DSA: Disallowed*, and the button *→ DSA* opens the tree to it. Press **2**
(disallowed) and **h** (hide) to see only what is disallowed, and where it sits.

#### Why does "Found in" say "Not next to this BOM"?

A BOM names files relative to the repository it scanned. Coxswain looks for them in the BOM's
own folder, which is where scanners write it (`repo/cbom.json`). A BOM copied elsewhere, or
from a scan of another checkout, finds nothing there. Paths that would climb out of the BOM's
folder (`../`) are never followed.

#### How do I get from a row to the file it is found in?

Put the cursor on the row and press **Enter**, or **Show the file** (**v**): the panel (in the
desktop app the other pane, so the BOM stays) shows the file with the cursor on it, and the
terminal app's view closes. The button is there only when the file is next to the BOM. An
asset found in several files lists each under *Found in* in the details: **Enter** on that line
(a click in the desktop app) shows that file instead.

#### The compare lists an asset as removed and added again. Why not as changed?

Assets are matched by what they are and where they sit. When a scan moves an algorithm to
another file, or learns its key size, it is a different asset by that measure, so the old one
is *removed* and the new one *added*. What changed only in its rating, such as a renewed
certificate, is shown as better or worse.

#### Can it rate against CNSA 2.0, or show the ratings for 2031?

Not yet: both apps rate with the NIST profile for the current year. The catalogue already
holds CNSA 2.0 and the dates on which ratings change, so a profile and year choice can follow.

#### How do I get the old F3 back in the terminal app?

In the view, **F3** again shows the BOM's source in the built-in viewer, as F3 does on any file.
**Esc** there brings you back to the BOM, and **Esc** again to the panels. To make F3 always show the source, turn off the module *Cryptography bills of materials* in
*Settings → Modules*.

#### Does it read SPDX files, or the vulnerabilities in an SBOM?

No. It reads CycloneDX 1.6 and 1.7, JSON and XML. A CycloneDX SBOM without cryptography opens
with its components, all *not rated*, and a line saying that views for software BOMs are to
come.

#### Why is the terminal app's sunburst coarse?

It is a picture drawn in half blocks, two pixels a character cell: it shows where the red is,
not the detail. Pick an arc and zoom in for more, or use the tree.

---

[← Previous: SQL over Parquet, CSV, Excel and SQLite files](sql.md) · [Next: Build provenance →](provenance.md)
