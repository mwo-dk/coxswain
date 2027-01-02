[← README](../../README.md) · [Docs index](../README.md) · [The preview pane](README.md)

# Data: trees, spreadsheets, databases and certificates

Structured files are shown by their structure: JSON, YAML and TOML as a collapsible tree, JSON
Lines, CSV and workbooks as tables, SQLite, Parquet and DuckDB as their tables and schema, and
certificates as the facts that matter, with expiry coloured.

![Four previews: mission.yaml as a tree with its first level open and counts per level, launches.db with its tables as tabs, each with its row count, a certificate expiring in 20 days shown in yellow, and an e-mail whose text is in the app's font with its blank lines](../screenshots/gui-previews-data.png)
*A YAML tree (**Tree** on), a SQLite database, a certificate chain's facts.*

## Contents

- [How to use it](#how-to-use-it)
- [Formats](#formats)
- [What you see](#what-you-see)
- [Tables: every row](#tables-every-row)
- [Coxswain's own index and store](#coxswains-own-index-and-store)
- [Settings and config.toml](#settings-and-configtoml)
- [In the terminal app](#in-the-terminal-app)
- [Questions](#questions)

## How to use it

1. Put the cursor on the file and press **Space** or **F3**.
2. A tree opens with its first level open (up to 500 entries of it). Click a ▸ (or press **→**
   on it) to open a level, **←** to close it.
3. **Tree / Source** (JSON, YAML, TOML) switches to the text.
4. A workbook, a CSV or TSV file, a SQLite database, a dBase table and a Parquet file open as
   [tables in blocks](#tables-every-row): a tab per sheet or table, every row, sorted with **S** and
   filtered with **/**. All but a dBase table also have **SQL…** (**Q**):
   [SQL over the file](sql.md), by DuckDB or SQLite, built in.

| Key | Desktop app | Terminal app |
|---|---|---|
| **Space** / **F3** | Shows or hides the pane | **F3** on JSON, YAML, TOML, a certificate or a property list opens its preview full screen, in [blocks](blocks.md); a workbook, a CSV or TSV file, a database, a dBase table or a Parquet file as [tables in blocks](#tables-every-row), full screen |
| **Enter** | Opens the file in its program | The same |

## Formats

| Files | Preview | Done by |
|---|---|---|
| `.json`, `.geojson`, `.yaml`, `.yml`, `.toml` | A tree with counts per level (`{12}` keys, `[3]` items), its keys in the file's order; every entry of a level is reached by scrolling; a YAML alias shows as `*name`, never expanded; the first 512 KB, 512 levels deep | Read in Rust: serde_json, [yaml-rust2](https://crates.io/crates/yaml-rust2), toml_edit |
| `.jsonl`, `.ndjson` | Every line in the [log view](logs.md): a column per key (**Columns**), coloured by a `level` field, filtered by a key's value, followed as it is written | Built in, the same in both apps |
| `.csv`, `.tsv` | [Every row as a table](#tables-every-row): the first line names the columns (a plain [title or comments above it](#a-csv-has-a-title-above-its-table-where-does-it-go) are left out); comma, semicolon or tab, whichever that line has most of (a `.tsv` is tab); **Source** for the text | Built in |
| `.xlsx`, `.xlsm`, `.xlsb`, `.xls`, `.ods` | [Every row](#tables-every-row), a tab per sheet named as the workbook names it; each cell where the sheet has it; the first row as the header, or the columns named A, B, C … ([below](#tables-every-row)); the value a formula had when the file was saved, numbers and dates as the cell shows them (`12.5%`, `2026-03-14`); a merged cell's value in its first cell. A web page, XML or text named `.xls` shows as one sheet | Built in, the readers search uses |
| `.dbf` | A dBase table: [every record](#tables-every-row) (not those marked deleted), and **Schema**: each field's type and length | Built in: [Old pictures and files](old-formats.md#dbase-tables) |
| `.db`, `.sqlite`, `.sqlite3`, `.db3` | A tab per table and view (*name (view)*) with its row count, [every row](#tables-every-row), and **Schema**: each one's `CREATE` statement | [SQLite](https://sqlite.org/), opened read-only |
| `.parquet`, `.pq` | [Every row](#tables-every-row) and **Schema**: each column's type | [parquet](https://crates.io/crates/parquet), with Snappy, Gzip, Zstd, Brotli and LZ4 |
| `.duckdb`, `.ddb` | Schema, table, estimated rows and column count per table | DuckDB, installed or in a container ([Previews made by tools](tools.md)) |
| `.pem`, `.crt`, `.cer`, `.der` | Each certificate in the file (a chain shows all): *Subject*, *Issuer* (*(CA)* for an authority), *Valid*, *Expires*, *Names*, *Serial* | Read in Rust |
| `.plist` | Binary or XML property lists, as highlighted XML | [plist](https://crates.io/crates/plist) |
| Coxswain's `index.bin` and `search.db`, wherever they are | What the name index or the search store holds ([below](#coxswains-own-index-and-store)) | Read in Rust, the store opened read-only |

## What you see

- **Trees:** keys in one colour, values in the colour of their type.
- **Tables:** a header row, then the rows.
- **Certificates:** one scrolling list of *name: value* lines, a blank line between two
  certificates, so a bundle of hundreds (a system's CA file) reads to its end. *Expires* says
  *in 20 days* or *expired 3 days ago*; yellow within 30 days, red once expired.
- **DuckDB:** the **Read tables** button when it cannot run by itself (an image to pull), the
  table otherwise.
- A workbook is read
  whole when it opens, its cells' text as far as 256 MB; a cell a sheet places past row 1,048,576
  or column XFD is left out, and a row shows its first 4,096 columns.

## Tables: every row

A workbook, a CSV or TSV file, a SQLite database, a dBase table and a Parquet file open as a [preview in blocks](blocks.md): in the desktop app in the pane, in the terminal app
full screen on **F3**. Each sheet or table is a tab of its own, named with its row count (`launch · 7`;
**Tab** to the tabs, **←** **→** to switch). **Schema** comes after them: a database's
`CREATE TABLE` and `CREATE VIEW` statements as written, a dBase table's fields
(`NAME C(20)`), a Parquet file's columns with their types. A CSV or TSV file has **Source**
instead: its text, a line a record (a line break inside quotes shown as a space), where **/**
finds a text and **N** goes to the next line holding it.

A workbook draws each sheet's first row as the header, as the desktop app always did. The button
**Name the columns A, B, C** above its tabs (key **H**, also in **Shift+F10**, **F9** and F1's
*This preview*) names the columns as the workbook's program does, the first row a row of its
own; the button then reads **First row is a header** and switches back. The choice holds for
every sheet while the preview is open.

| Key | What it does |
|---|---|
| **↑** **↓**, **PgUp** **PgDn**, **Home** **End** | Move through the rows; only the rows on screen are read |
| **←** **→** (in the table) | Scroll the columns sideways, a column at a time; the header goes with them |
| **S** | Sort by the next column, again the other way: `▲` or `▼` after its name. Numbers sort as numbers |
| **/** | Filter: type, then **Enter**; only the rows with the text in a cell stay (case does not matter). An empty filter shows every row again |
| **N** / **Shift+N** | The next or the previous row of the filter |

The count of a large file grows while it is counted: *at least 120,000* until it is done. The
counting goes on beside the table, which can be scrolled at once. Sorting and filtering read
every row once, and stop after 20 seconds with *Took too long*. A sort made while the count
still runs is made again once it is done. A database's view, or a table without a rowid, is read
in one go for a sort or a filter, and about 64 MB of the rows it then shows are kept (for one table
at a time), so scrolling through them reads nothing again; past that each screen is one query. A
column is a column of the table's first level: a
Parquet file's nested field is one column.

Each column is as wide as its name or its widest value shown, 40 characters at most (a Chinese,
Japanese or Korean character or an emoji counts as two), so a table of a hundred columns stays
readable: what does not fit is left out on the right, and the table moves sideways a column at a
time. **←** **→** do it while the table has the focus, in both apps, the header with the rows. In
the desktop app the **‹** **›** buttons at the header's right end and the wheel sideways (or
**Shift** and the wheel, a column a notch) do it too. There the columns only grow as rows come in
while you scroll down; after a sort or a filter they are measured again, and the table starts
again at its first column, as in the terminal app. A column is never wider than the pane: in a
narrow one a long value ends in `…`. Both apps say **←** **→** *Scroll a table sideways* where it
applies: the key line and **Shift+F10** in the terminal app, the buttons' tooltips in the desktop
app, and F1's *This preview* in both.

A value is shown on one line, cut with `…` after 200 characters, a dBase text field's too. A CSV
field longer than 4 KiB is read that far and shown cut; a line past 4,096 fields shows the first
4,096. A CSV line ends at a line feed, at CR LF (or CR CR LF), or at a CR alone (the *CSV
(Macintosh)* that Excel for Mac saves); a record of more than 64 MB with no line end ends there, its last field
shown cut, so a file without line ends opens at once.

![The desktop app with flights.parquet under the cursor: the preview pane says Parquet, with the tabs flights · 300 and Schema, a Filter line, and the table moved three columns to the right with →, so it starts at vehicle, then pad, crew, apogee_km and max_q cut at the pane's edge, each column as wide as its values, the ‹ › buttons at the right end of the header and the cursor on the third row](../screenshots/gui-tables.png)

![The terminal app in Classic blue with launches.db full screen: the tabs crew · 3, launch · 7, telemetry · 930, failures (view) · 1 and Schema above; the launch table sorted by date, newest first (▼ after date), the cursor on the fourth row, and the key line at the bottom](../screenshots/tui-tables.png)

## Coxswain's own index and store

The name index (`index.bin`) and the search store (`search.db`) are shown as what they hold, not
as bytes or tables. Each is known by what is inside it (the index by its first eight bytes, the
store by its tables), so a copy elsewhere, under another name, is shown too; *Where* then says
*a copy; Coxswain uses …* and names the one in use. A file that starts like an index but is
not as long as its own header says, or one over 1 GB (some 30 million names), is shown as an
ordinary file instead, without being read whole.

![The desktop app with ~/.cache/coxswain open and index.bin under the cursor: the preview says Coxswain's name index, with the buttons Settings at Disk use and Clear, Entries 1183: 687 files, 496 folders, Inside archives, Built, Size, Where, Folders indexed /home/demo, and Folders with the most entries](../screenshots/preview-index-bin.png)

| `index.bin` | Shows |
|---|---|
| *Entries* | All names, and how many are files and folders |
| *Inside archives* | Archives looked into, and the entries inside them (when search inside archives is on) |
| *Built* | When the index was last built, and how long it took (*not noted* for an index from before 2.16) |
| *Size*, *Where* | The file's size, its path, and whether it is the one Coxswain uses |
| *Folders indexed* | `[search] name_roots`, or `/` (every drive on Windows) |
| *Folders with the most entries* | The ten with the most names below them; a folder that is mostly one of its own folders gives way to that one |
| *Left out* | `[search] name_exclude`; each folder with a `.nosearch` file (named, its text not read); files only in the cloud (named, their text not read) |

![The preview of search.db: Coxswain's search store with Files known 288, Files read for their text 210, Waiting to be read 0, Without text to read 131, Only in the cloud 0, Last read, Size 1.8 MB, Where, then Files read, by kind: without an extension 44, .java 44, .md 14 …](../screenshots/preview-search-db.png)

| `search.db` | Shows |
|---|---|
| The first part | Files known, files read for their text, waiting to be read, without text to read, only in the cloud (not read), when a file was last read, the size with the write-ahead log, where |
| *Files read, by kind* | The twelve extensions with the most files read, then *N other kinds*, git commits and files inside archives |
| *Meaning* | Passages with their vectors and the files they are of (a long file with the vectors of the part read in time counts too), the model that made them, files waiting for theirs |
| *Size per part* | Text, vectors, duplicate hashes, files and sizes, the rest: SQLite's own count of each table's pages |
| *Latest errors* | The last ten, newest first: when, the file, what (a server that refused a file, a scan that failed, *took too long*, *could not be read to its end*, *read only in part*, and, in a build with plugins, a plugin named with *this plugin failed five times: it reads no more files until the next scan*, *this plugin took 30 seconds in this scan: it reads no more files until the next scan*, or *this plugin reads no files until the next scan* followed by why it could not be loaded, and *plugins' choices could not be read: files plugins read are left as they are* when `config.toml` or the plugins folder could not be read), the store's own words in your language |

Above them: **Settings at Disk use** opens Settings at *Privacy and updates* → *Disk use*
([Disk use](../reference/disk-use.md)), and on the one Coxswain uses **Clear** (a second click
confirms; the store is emptied through the search helper while it runs). A copy has no **Clear**:
delete it like any file.

The store is opened read-only (SQLite's own read-only mode), so nothing is written to it, its
write-ahead log or the helper's work, while you look; the index file is only read.

In the terminal app, **F3** on either file shows the same in the built-in viewer, then *Settings at this:
F9 → Disk use, or coxswain --settings=disk* and, for the one in use, *Clear it: Delete on its row
there, or coxswain --disk clear index*.

![The terminal app's built-in viewer with index.bin.txt in Classic blue: line numbers, Coxswain's name index, Entries, Inside archives, Built, Size, Where, Folders indexed (/home/demo), Folders with the most entries, Left out, then Settings at this: F9 → Disk use, or coxswain --settings=disk, and the key line at the bottom](../screenshots/tui-index-bin.png)

## Settings and config.toml

None for the built-in formats. DuckDB uses `[preview.images] duckdb` (default
`ghcr.io/mwo-dk/coxswain-duckdb:latest`, pinned: Coxswain's own image of DuckDB's released
command line, as DuckDB publishes none; `""` for no container, which takes *Container* out of
its choices) and the rest of [`[preview]`](tools.md#settings-and-configtoml).

## In the terminal app

**F3** on JSON, YAML and TOML opens their tree full screen, in [blocks](blocks.md): **→** opens a
node, **←** closes it, the source a **Tab** away. A certificate shows its fields, a property
list its XML, each with the file a **Tab** away. A DuckDB database shows its tables' rows as a
table once DuckDB has read them. A CSV or TSV file, a database, a dBase table or a Parquet file
opens as [tables in blocks](#tables-every-row), full screen, and a workbook (`.xlsx`, `.xlsm`,
`.xlsb`, `.xls`, `.ods`) the same, a tab a sheet. Coxswain's own `index.bin` and `search.db` as
[what they hold](#coxswains-own-index-and-store).

![the terminal app (Classic blue) with mission.yaml full screen after F3: the tabs Tree and Source, the tree with its first level open (▾) and its keys in the file's order, counts in {} and [], the key line at the bottom (scene tui-data-tree.png in scenes.py)](../screenshots/tui-data-tree.png)

## Questions

#### My JSON file shows as text, not as a tree.

It does not parse, it is over 512 KB, it nests deeper than 512 levels, or (YAML) it holds more
than one document. Then a line says why and the source is shown instead. Fix the error (the source view shows where) or open it with **F4**.

#### Does the preview show a workbook's formulas?

No: each cell shows the value its formula had when the workbook was last saved, as the cell shows
it (a date as a date, a percentage with `%`), as Excel and LibreOffice keep it in the file. A
merged cell shows its value once, in its first cell. Open the workbook with **Enter** to see or
change its formulas.

#### How do I sort or filter a table?

Press **S** in the table (Shift+F10 or F9 list it under *This preview* too): it sorts by the first
column, **S** again the other way, then by the next column. Press **/**, type, then **Enter** to
keep only the rows with that text; **/** and **Enter** on an empty line show every row again.

#### A table has many columns. How do I see the ones on the right?

Press **→** in the table (**Tab** to it first): the table moves a column to the left, so one
more shows on the right; **←** moves it back. In the desktop app the **‹** **›** buttons at the
right end of the header, or the wheel sideways (**Shift** and the wheel), do the same. A column
is as wide as its name or its widest value, at most 40 characters; a longer value is cut with
`…`.

#### A CSV has a title above its table. Where does it go?

It is left out of the table, so the line under it names the columns, and the status line says how
many such lines there are: *lines above the table left out: 1*. **Source** (the file's text, the
tab after the table) still shows them. This is done only where the line can be nothing else:

- blank lines at the top;
- Excel's `sep=;` as the first line;
- a title of one field, or a comment that starts with `#`, over a table of two columns or more
  whose lines all have the same number of fields, whose column names all start with a letter, and
  which has two rows or more and a column of numbers. The table's separator counts: `Sales, 2026`
  is one field over a table with semicolons. Where the first line's own separator parts every line
  into as many fields, the first line is the header, whatever else the lines hold.

Anything else stays in the table, and the first line names the columns: a file of one column whose
texts hold commas, a header that starts with `#` (`#id,name` with no other line of names under it, or
`# id, name` right above rows with as many fields), a title over a table without numbers, or one with the table's separator in it
(`Exported: Monday, 4 May` over a table with commas). Delete such a title to see the table under it.
[SQL over the file](sql.md#does-a-query-over-a-csv-see-every-row-of-the-file) tells a header from a
comment by the same rule, but leaves out titles and comments that the table keeps.

#### Why does the row count say *at least*?

The rows of a large file are counted beside the table, so it shows at once. Until the count is
done it says *at least* and the number found so far; it then turns into the count. A count that
takes over two minutes stops, and stays *at least*.

#### Is it safe to preview a database another program is writing to?

Yes. A SQLite file is opened read-only and as unchanging: Coxswain writes nothing to it, takes no
lock and makes no `-journal` or `-wal` file beside it. Its views and triggers cannot call
functions with side effects. Each read of rows stops after two and a half seconds (*Took too
long*), so a huge database never holds up the pane or the terminal app.

What the other program has written only to the database's write-ahead log (the `-wal` file
beside it) and not yet into the file is not shown; the preview's line then says *Changes still
in its write-ahead log (-wal) are not shown.* A file named `.db` that is no SQLite database (a
`Thumbs.db`) is shown as it was before: in the built-in viewer, as text or hex.

#### Why does search.db not show its tables like other databases?

It is Coxswain's own search store, so its preview says what it holds (files read, vectors,
errors, size per part) instead. Any other SQLite file shows its tables. A copy of the store is
known by its tables too, and shown the same way.

#### Does looking at index.bin or search.db slow the search helper?

Hardly: the index file is read once, the store with a read-only connection that writes nothing.
On a store of a million files counting by kind takes a second or two, after which the preview
shows.

#### Why does a DuckDB file need a program, when SQLite does not?

SQLite is built into the app; DuckDB's file format needs DuckDB itself. Install `duckdb`, or
pull Coxswain's DuckDB image (Settings → Previews → Preview tools, **Pull** on the *DuckDB
databases* row, about 25 MB; terminal app: **P** there), or press **Read tables** in the preview,
which pulls it the first time. With `[preview.images] duckdb = ""` that row says *Used now:
nothing: install duckdb* and *Container: no image; name one under [preview.images] duckdb in
config.toml* with **Open config.toml** (terminal app: **O**), *Container (no image)* is greyed
out, and a *Container* choice made before uses the installed `duckdb`.

#### Why does a YAML file show `*base` where I expected its values?

That is a YAML alias: the file says "the same as `&base`" there. The tree shows the alias by its
name and never copies the values in, so a small file of aliases cannot grow into millions of
nodes. Open `&base` in the tree to see them, or **Source** for the text.

#### Why is a certificate's expiry yellow?

It expires within 30 days: its *Expires* value is drawn in yellow (the warning colour), in both
apps. Red means it has expired. A `.pem` with a chain shows every
certificate in it, the server's first.

#### Which compressions can Parquet files use?

Snappy, Gzip, Zstd, Brotli and LZ4, in both apps; nothing to install.

#### What do `P1Y2M3DT1H2M3.004S` and `�` mean in a Parquet table?

The first is an `INTERVAL` value (DuckDB writes them), shown as an ISO 8601 duration: here 1 year,
2 months, 3 days, 1 hour, 2 minutes and 3.004 seconds, in both apps. `�` stands in a column
the preview cannot read: one with a type it does not know, a damaged one, or one that needs more
than the 1 GB a column may hold ([Limits](safety.md#limits)). The other columns of the row still
show. After 16 such columns the rest of the row group is not read and shows `�` too, so a
damaged file stays quick. When no column can be read, the table says why instead.

#### A Parquet file's table says it needs more than 1024 MB. Why?

A Parquet file says itself how large its parts are, and a few bytes can ask for all the memory. So
a preview counts what it holds of a column, and stops at 1 GB ([Limits](safety.md#limits)). Ordinary
files stay far below: their pages are about a megabyte each. What comes near it is a single page
of hundreds of megabytes, or a list in one row of about 5 million values (some 40 MB of numbers):
each value in a list is counted with what the preview keeps beside it.

#### A Parquet file says its fields are nested more than 100 levels deep. Why?

A Parquet file's schema can nest groups inside groups, and reading one costs room on the stack for
every level. A file nested thousands of levels deep ended the app. So a preview first measures the
schema at the end of the file, before the Parquet library reads it, and past 100 levels it shows
this message instead of the table, in both apps. Files that programs write stay far below: a list
of maps of groups is about six levels deep. A schema it cannot read exactly as the library would is
refused as damaged ([Limits](safety.md#limits)).

#### A Parquet file says its list of columns and row groups would take too much memory. Why?

At its end a Parquet file lists its columns and row groups, the footer. The Parquet library makes
room for every list in it by the length the list claims, before reading it, and holds each part
several times over: every column, for one, keeps a copy of the names of the groups above it. A few
bytes could ask for gigabytes. So a preview first reads the whole footer itself: every list in it
must hold what it says, and what the library will hold of it is added up. Past 512 MB the preview
says so instead of showing the table, and so it does for a footer over 256 MB
([Limits](safety.md#limits)). Most files that programs write stay below: 2,000 columns in 300 row
groups have a footer of some 50 to 100 MB and take about 400 MB. With statistics for every column,
as pyarrow writes them, the edge is about 2,300 columns in 300 row groups; a wider file opens in
its own program.

#### Can I edit a cell in the table?

No, previews only read. Open the file with **Enter** in its program.

---
[← Previous: PowerPoint and Office](office.md) · [Next: SQL over Parquet, CSV, Excel and SQLite files →](sql.md)
