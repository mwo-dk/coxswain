# Integration tests

Most tests here run with `cargo test --workspace`; a few are opt-in (each file's top comment
says how). `real_files.rs` is one: it runs with `COXSWAIN_REAL_FILES=1`, and in every nightly
run (`.github/workflows/nightly.yml`), never on pull requests. `preview_speed.rs` is another
(below).

## Real files

`real_files.rs` downloads files that Excel and ChessBase made, from where they are published,
and reads each as the apps do: a workbook's preview text and search text (and its passages
from the whole file), a ChessBase archive's table of games, every game on the board (no move
left unplayed, none cut short), its annotations and Find's line per game; then the search store
reads the folder of them all and must find each by a word of its own. `gui/src/real-files.test.js`
then shows each workbook's sheets as the desktop app's table preview does (SheetJS).

```sh
COXSWAIN_REAL_FILES=1 cargo test -p coxswain-core --test real_files -- --nocapture
cd gui && COXSWAIN_REAL_FILES=1 node --test src/real-files.test.js
```

- Each file is pinned by its SHA-256 and kept in `target/tmp/real-files` (never the user's
  cache). The test runs in a home of its own there (`HOME`, `XDG_*`).
- Offline, or a site down: the file is skipped with a `::warning::` line (the nightly run shows
  it on its page), and the test passes. A file whose bytes changed fails the test: look at the
  new file, then pin it again.
- No file is committed. Their licences:

| Files | Source | Licence |
|---|---|---|
| `excel-2010.xlsb`, `excel-2013.xlsb`, `excel-2016.xlsb` (8 KB each) | [DBHeise/fileid.testfiles](https://github.com/DBHeise/fileid.testfiles), saved by Excel 2010, 2013, 2016 | MIT |
| `attica-kteo-2018.xlsb` (10 KB, Greek) | [data.gov.gr](https://data.gov.gr/dataset/pepragmena-genikhs-diey8ynshs-metaforwn) | CC BY 4.0 |
| `barnet-absence-2019-09.xlsb` (45 KB, dates) | [open.barnet.gov.uk](https://open.barnet.gov.uk/) | Open Government Licence |
| `wrmp24-supply-demand.xlsb` (5.7 MB, 17 sheets, a million cells) | [Environment Agency](https://www.data.gov.uk/dataset/water-resource-management-plan-supply-demand-balance-forecast-collated-data) | Open Government Licence |
| `yorkshire-water-pr19-*.xlsb` (9.3 MB, 65 sheets; 5.8 MB, 154 sheets) | [Yorkshire Water on Data Mill North](https://datamillnorth.org/dataset/pr19-models-and-data-tables) | CC BY 4.0 |
| `twic1134.cbv` (0.8 MB, 6,117 games) | The Week in Chess 1134, as kept in [antoyo/uncbv](https://github.com/antoyo/uncbv)'s tests | The repository GPL-3.0; the games TWIC's, free for personal use |
| `WA_*.cbv`, `NWC-*.cbv` (12–48 KB, 7–230 games, annotated) | [Northwest Chess](https://nwchess.com/articles/games/WA_games_cb.htm), published for download | None stated: downloaded, never committed |

`NWC-2026-02-pgn.cbv` is ChessBase's backup of a PGN database: the archive holds a `.pgn` file,
no `.cbh`. No real archive of several databases was found (ChessBase's *Backup database* makes
one archive per database).

## Long documents, by meaning

`long_meaning.rs` reads long documents kept whole (*Long files: Everything*) with the built-in
model: Word and OpenDocument texts of 60,000 to 700,000 words (one over the 4 MB kept of most
files, so read line by line again) and, where LibreOffice is installed, PDFs of about 100, 160
and 260 pages made from them. Each file must be done with as many vectors as it has passages, every fact
written into a file must be in one of its stored passages, and the facts must find their file
by meaning. It prints the first pass's time and the memory held. A second part reads a Word
text whose reader runs out of its 20 seconds: kept in part, not read again at the next scan,
read once more a day later (the test moves its time back a day).

```sh
COXSWAIN_LONG_MEANING=1 cargo test --release -p coxswain-core --test long_meaning -- --nocapture
COXSWAIN_LONG_MEANING=part cargo test --release -p coxswain-core --test long_meaning -- --nocapture
```

The model (about 470 MB) is downloaded into a home of its own under `target/tmp/long-meaning`,
never the user's cache. The first takes about 45 minutes on the built-in model's two threads.
On a fast machine the reader gets through the tags in time: the second part then says it was
skipped. To try it there, slow the test process while it reads them, as the hand test for 2.36
did: once the store holds about 5,800 staged passages (`SELECT count(*) FROM chunks WHERE file <
0` in `slow.db`), stop and continue the process by its PID, 0.9 s stopped in every second.

## The previews' speed gate

`preview_speed.rs` holds every preview that moves to the preview contract
([docs/plugins/interactive.md](../../../docs/plugins/interactive.md#the-speed-gate)) to the work
today's preview does: at most as much, counted, never timed.

```sh
cargo test --release -p coxswain-core --test preview_speed -- --ignored --nocapture
```

- **Three files, made in the test** under `target/tmp` in a home of its own, and removed when it
  ends (about 2.1 GB at the most, a minute or two): a zip of 4 GiB that takes about 30 MB of disk
  (200,000 small files in nested folders behind one stored 4 GiB file of zeros left as a hole, so
  every entry lies past 4 GiB: zip64), a PDF of 2,000 pages in four forms (a flat and a balanced
  page tree, each with a cross-reference table and with a cross-reference stream and object
  streams), and a PGN of 10 million varied games (1.6 GB). Beside the zip, two smaller archives,
  the harder cases for reading by range: a solid 7z (one stream for all its files) and a
  `tar.zst`, each of 13,000 files in nested folders and a largest folder of 5,000. The archive
  preview (`preview::archive`) is driven over a copy of each archive, so nothing kept from the
  old path's reading helps it, and held to the old path's counts.
- **Three scenarios each, with a screen of 50 rows** (a page for the PDF): open (the first
  screen), scroll (20 screens or pages down; the zip's in its largest folder, of 50,000 files) and
  jump to the end (the last screen; the PGN's last game on its board).
- **Two counts**, each from the file's open to the scenario's end, so a preview may do its work
  later than the old one, never more of it: bytes read, and items made (entries decoded, rows,
  games parsed, pages; for today's previews counted by the test from what they return and the
  directory they read whole, for a migrated one by its own `Work`). The bytes are the process's own (`work::process_bytes_read`, Linux's
  `rchar`): today's previews have no handle to count on, and a test binary of one test reads
  them alone. A preview on the contract also counts on its own handle (`work::Work`: its
  `Files` owns one, shared with its reader threads; `Work::counted` wraps a reader), which unit
  tests read when several run at once. The number of read calls is not counted: it follows
  buffer sizes.
- **The baseline** is the table `BASELINE` at the top of the test, today's previews counted.
  Each count may pass it by nothing (the bytes by 4 KiB, what reading the count costs). A
  preview's migration replaces its old code in the same pull request and keeps the baseline;
  while both exist there, `assert_costs_at_most(1.25, old, new)` times them too, a tripwire for a
  cost the counts miss. The `--nocapture` output prints the table as measured, to paste in when
  a baseline is taken again (a reader that does less work, a file changed), which a pull request
  says and explains.
- **Where it runs:** Linux only (the counts are the same everywhere), in
  `.github/workflows/preview-speed.yml`: in every nightly and Release run, and on pull requests
  that change a preview or a reader it measures (its `paths`). Never in `cargo test`, which skips
  it (`#[ignore]`).
