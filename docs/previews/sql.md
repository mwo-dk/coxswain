[← README](../../README.md) · [Docs index](../README.md) · [The preview pane](README.md)

# SQL over Parquet, CSV, Excel and SQLite files

The preview of a Parquet, CSV or TSV file, an Excel or OpenDocument workbook or a SQLite
database has an **SQL…** button: type a query and it runs over the file. The file is the table
`data`, so `SELECT city, count(*) FROM data GROUP BY city` counts its rows by city. The answer
opens in a tab of its own, **SQL**, beside the file's own tables, and can be sorted like them.
Both apps have it.

| File | Run by | The tables a query sees |
|---|---|---|
| Parquet (`.parquet`), CSV or TSV (`.csv`, `.tsv`) | DuckDB, built in | `data`: the file |
| Workbook (`.xlsx`, `.xlsm`, `.xlsb`, `.xls`, `.ods`) | DuckDB, built in | Each sheet by its name; the first sheet also as `data` |
| SQLite database | SQLite, built in, in SQLite's own SQL | Each table and view by its name |

![The desktop app's preview pane on flights.parquet: the SQL… button above the tabs flights · 300, Schema and SQL · 3, the SQL tab open with a GROUP BY answer of three rows (pad, flights, fuel, top_km), and the status line The query gave 3 rows: they are in the SQL tab](../screenshots/gui-previews-sql.png)

## Contents

- [How to use it](#how-to-use-it)
- [Workbooks](#workbooks)
- [SQLite databases](#sqlite-databases)
- [What a query can reach](#what-a-query-can-reach)
- [What you see](#what-you-see)
- [What it needs](#what-it-needs)
- [In the terminal app](#in-the-terminal-app)
- [Questions](#questions)

## How to use it

1. Put the cursor on a `.parquet`, `.csv`, `.tsv` or `.xlsx` file or a SQLite database and press
   **Space** (desktop app) or **F3**: its rows show as a [table](data.md#tables-every-row).
2. Press **Q**, or click **SQL…** above the tabs. The line asks for the query: *SQL over this
   file (the table data):* (a database: *SQL over this database (SQLite's SQL, its tables by
   name):*). It starts with the last query typed, at first `SELECT * FROM data LIMIT 100` (a
   database: its first table, `SELECT * FROM "orders" LIMIT 100`). That ready-made query is
   selected, in both apps: typing replaces it, **Backspace** or **Delete** empties the line, and
   **→** keeps it, to change its end. A query of your own is not selected: the cursor is at its
   end.
3. Type the query and press **Enter**. While it runs, the status line says *Running the query…
   Esc stops it*, and the button is **Stop the query**.
4. The answer opens in the **SQL** tab, its row count in the tab's name (*SQL · 7*). Press **S**
   to sort it by the column under the cursor, as the file's own table.

| Key | Where | What it does |
|---|---|---|
| **Q** | A Parquet, CSV, TSV, workbook or SQLite preview | Asks for a query (the **SQL…** button) |
| **Enter** | The query line | Runs it |
| **Esc** | While a query runs | Stops it at once (the **Stop the query** button) |
| **Esc** | The query line | Leaves the line, runs nothing |
| **S** | The SQL tab | Sorts the answer by the column under the cursor |
| **← →** | The tabs | The file's table, its schema, the SQL tab |

The button is in the action menu (**Shift+F10**), the F9 command list and F1's *This preview*
while the preview has the focus, with its key. Over a Parquet, CSV or workbook file any SQL
DuckDB knows can be used: `SELECT` with
`WHERE`, `GROUP BY`, joins of `data` with itself, window functions, `DESCRIBE data`,
`SUMMARIZE data`, `FROM data`. One query at a time: DuckDB's own parser must find exactly one
statement in it, and a `SELECT` once prepared, or nothing runs. A second statement says *One
statement at a time*; `COPY`, `SET`, `CREATE` or `ATTACH` says *Only a query that reads can
run*. A `;` at the end is left out. `PIVOT` needs its columns named with `IN`, as in
`PIVOT data ON city IN ('Oslo', 'Rome') USING sum(score)`: without the list, DuckDB would first
run a query of its own to find them, which is a second statement.

## Workbooks

![The desktop app's preview pane on budget.xlsx: the SQL… button and Name the columns A, B, C on one line above the tabs 2026 · 6 and SQL · 6, the SQL tab open with Month and per_launch, January 920.0 first, and the status line The query gave 6 rows: they are in the SQL tab](../screenshots/gui-previews-sql-workbook.png)

A workbook's sheets are read by Coxswain's own reader, the one its preview uses, held to the
same bounds (at most 256 sheets, four million cells and 256 MB of text). Each sheet becomes a
table named as the sheet, so `SELECT * FROM "Budget 2026"` reads that sheet (quote a name with
spaces or other signs in it, in double quotes); the first sheet is also the table `data`, unless
a sheet is named `data`. A sheet without a name is `sheet1`, `sheet2`, by its place.

- **Column names** follow the preview's choice above the tabs (**H**): with the first row as the
  header (the default), its cells name the columns, and a column with an empty first cell keeps
  its letter (`C`); with *Name the columns A, B, C*, the columns are `A`, `B`, `C` and the first
  row is data. Two columns of one name (case aside) become `name`, `name_2`.
- **Values** are what the preview shows: a formula's value as last saved, a number as a person
  reads it (`1840`, `12.5%`, `2026-03-14`). Each column then takes a type only when no value in
  it would change by it: whole numbers (`BIGINT`), numbers (`DOUBLE`), dates (`2026-03-14`,
  `DATE`), dates with a time (`2026-03-14 10:30`, `TIMESTAMP`), `TRUE`/`FALSE` (`BOOLEAN`); else
  it stays text. So `SELECT sum(amount) FROM data` adds numbers, while a column with `12.5%`, a
  code with a leading zero (`02134`) or an id too long for a whole number in it stays text,
  as does one with decimals beside a whole number of more than 15 digits
  (`replace(share, '%', '')::DOUBLE` makes a share a number).
- **Empty rows** are left out, and an empty cell is `NULL`. Columns past the 4,096th are left
  out, as in the preview.
- A workbook whose sheets would make more than 8,388,608 places (its rows that hold a cell,
  times its width, every sheet together) is refused: *This workbook is too large for SQL*.

The workbook is read again for each query, so a query over a large one takes a moment before it
starts.

## SQLite databases

A SQLite database is queried by SQLite itself, built into every build of Coxswain, in SQLite's
own SQL (not DuckDB's). Its tables and views keep their names: `SELECT * FROM orders`,
`SELECT * FROM "order lines"`. `sqlite_schema` lists them, and `PRAGMA table_info(orders)` or
`SELECT * FROM pragma_table_info('orders')` gives a table's columns.

Each query runs in a process of its own, as with DuckDB, and the database is opened as the
preview opens it: read-only and as unchanging (`immutable`), so SQLite takes no lock and makes
no `-journal`, `-wal` or `-shm` file beside it, defensive, its schema not trusted (its views
and triggers cannot call functions with side effects), and with writes refused
(`query_only`). Then the query is held to reading:

| What | So that |
|---|---|
| One statement, which SQLite finds read-only | `INSERT`, `UPDATE`, `DELETE`, `CREATE`, `DROP`, `VACUUM`, `BEGIN` and a second statement are refused before anything runs |
| An authorizer that lets the query read tables and call functions, and nothing else | `ATTACH` (which would open another file), `DETACH`, `VACUUM INTO` (which would write one) and every `PRAGMA` but `table_info`, `table_xinfo`, `table_list`, `index_list`, `index_info`, `index_xinfo` and `foreign_key_list` are refused: *Only a query that reads can run* |
| No database may be attached | Even a way round the authorizer finds none |
| `load_extension` refused | No library is loaded |
| `temp_store` in memory | A large sort or a temporary index is held in the process's memory, bounded as below, never written to a file |

What another program has written only to the database's write-ahead log is not seen, as in the
preview. A value is shown as text, a number as SQLite writes it (`3.0`, `1.0e+300`), a blob as
its size (`<3 bytes>`).

## What a query can reach

This file and nothing else. The rest of this part is about DuckDB; a SQLite database is opened
and held as [above](#sqlite-databases), in a process held the same way. Each query runs in a
process of its own: the app starts itself
again to run it (as it does to draw a plugin's picture), and that process opens DuckDB by one
function in `coxswain-core` (`sql::open`), which sets, before the query runs:

| Setting | So that |
|---|---|
| `allowed_paths` is this file, `enable_external_access` off | No other file, folder, glob or URL can be read, and `ATTACH` and `EXPORT DATABASE` are refused. A workbook's cells are read by Coxswain before DuckDB is shut in, so for a workbook `allowed_paths` is empty: DuckDB may open no file at all |
| DuckDB's parser must find one statement, a `SELECT` once prepared; then it is handed to `query()` as one string | Only one `SELECT` runs: `COPY … TO` (which could otherwise write over this very file), `SET` and a second statement are refused before anything runs, whatever `)`, `;` or quotes the query holds |
| Each value is cut to 201 characters inside DuckDB | A long value is never handed over whole |
| `autoinstall_known_extensions`, `autoload_known_extensions` and `allow_community_extensions` off | No extension is installed or loaded |
| `temp_directory` empty | Nothing spills to disk |
| `memory_limit` 512 MB, at most four threads and four that read ahead | A query whose data needs more ends with *Out of Memory Error* |
| The process held to 2 GB of memory by the system (below) | What DuckDB does not count against its 512 MB (long values built whole, such as five `repeat('x', 400000000)` in one row) is held too: the query ends with *Out of Memory Error: Allocation failure*, or, when the process is stopped, the SQL tab says *The query ended without an answer*; the app goes on |
| `lock_configuration` on | A query cannot change any of these back |

Each system enforces the bound its own way:

| System | What is held |
|---|---|
| FreeBSD, NetBSD | The address space, to 6 GB (`RLIMIT_AS`): their data size counts only the heap, and what DuckDB and the memory allocator only reserve counts in the address space, so the bound is higher than elsewhere |
| OpenBSD | The data size (the heap and anonymous maps), to 2 GB (`RLIMIT_DATA`), or to your class's `datasize-max` when that is lower |
| Linux, Android | The private writable memory, to 2 GB (`RLIMIT_DATA`); what is only reserved does not count |
| macOS | Nothing the system enforces: the app watches the process's memory footprint and stops it past 2 GB |
| Windows | The process's committed memory, to 2 GB (a job's memory limit) |

A system that refuses the limit runs no query: the SQL tab says *SQL cannot run here*. A crash
of DuckDB, SQLite or the workbook reader, on a damaged or crafted file, ends that process only,
and the SQL tab says so.

The DuckDB built into Coxswain's release files and packages also has no HTTP client and no
installer of extensions: they are left out of the program when it is built, so no query can
reach the network whatever its settings say. A query that tries gets DuckDB's error, in the SQL
tab and the status line. A build from crates.io with `--features sql` has DuckDB as published,
with both, and relies on the settings above alone.

## What you see

- Above the tabs: **SQL…** (key **Q**), or **Stop the query** (key **Esc**) while one runs. A workbook has its header choice (**H**) on the same line, after it.
- The **SQL** tab, last among the tabs. Before the first query it says what to press; after a
  query it holds the answer as a table, its columns named as the query names them, empty cells
  for NULL. A value longer than 200 characters is cut with **…**. A mistake (a misspelt column,
  a syntax error) is shown in red in its place, in DuckDB's words (SQLite's for a database).
- The status line: *The query gave 7 rows: they are in the SQL tab*. An answer of more than
  100,000 rows, more than two million cells or more than 64 MB of text keeps the first ones and
  says so: *The query gave more rows than are kept*. Add a `LIMIT` or a `WHERE` to see the rest.
  For a CSV with a title or comments above its table it goes on: *lines above the table left out:
  2* ([why](#does-a-query-over-a-csv-see-every-row-of-the-file)).
  For a CSV whose lines do not all end alike: *the file's lines end in both LF and CRLF, so Coxswain
  read it, not DuckDB* ([why](#why-does-the-status-line-say-that-coxswain-read-my-csv)).

## What it needs

Nothing to install. SQL over a SQLite database needs no DuckDB: every build has it, the
illumos build, the OpenBSD port and pkgsrc among them. DuckDB, for Parquet, CSV and workbooks,
is in the release files and packages (the archives and installers
on GitHub, the FreeBSD port and `pkg`, Flatpak, Nix, Termux, Homebrew, WinGet). It is a cargo feature, `sql`, off by default,
because DuckDB adds about 45 MB to each program and half an hour to a build from scratch. So these
build without it, and their Parquet, CSV or workbook preview has no **SQL…** button, with a
notice once that SQL is not in that build (a SQLite preview keeps its button):

- the FreeBSD port built with its `SQL` option off (`make config`, or
  `sysutils_coxswain_UNSET+=SQL` in `/etc/make.conf`), for a machine with less than about 8 GB of
  memory: [FreeBSD](../systems/freebsd.md#building-from-source);
- the OpenBSD port and pkgsrc on NetBSD, which build with the default features;
- the illumos build, because DuckDB does not build there;
- `cargo install --locked coxswain` and a build from a clone, unless given `--features sql`
  (`cargo install --locked coxswain --features sql`; the desktop app: `-F coxswain-gui/sql`). On OpenBSD
  and NetBSD `cargo install --locked coxswain --features sql` fails: it builds DuckDB as published, which
  does not compile there yet. A build from a clone (or the release archive's source) works, as
  it carries the fix.

## In the terminal app

![The terminal app full screen on launches.db in Classic blue: the [q] SQL… button, the tabs crew, launch, telemetry, failures (view), Schema and SQL · 2, the SQL tab open with outcome, launches and first for early cut-off and nominal, and the status line The query gave 2 rows: they are in the SQL tab](../screenshots/tui-sql.png)

The same button, keys and tab, in the [full-screen preview](blocks.md) **F3** opens. The query
is typed on the bottom line, as a filter is. The desktop app shows the button and the tab in
the preview pane, the query in a line under the button, with the button's tooltip saying what
it does.

## Questions

#### How do I run a query?

Preview a Parquet, CSV or TSV file, a workbook or a SQLite database (**Space** or **F3**), press
**Q** or click **SQL…**, type the query and press **Enter**. The file is the table `data` (a
workbook's sheets are tables by their names too); a database's tables keep their names. The
answer opens in the **SQL** tab.

#### How do I query another sheet of a workbook?

By its name: `SELECT * FROM "Sheet 2"`, in double quotes when it has a space or another sign.
The first sheet is also `data`. Sheets can be joined:
`SELECT * FROM data JOIN Prices USING (item)`. See [Workbooks](#workbooks).

#### Why does a column of numbers in my workbook stay text?

A column takes a number type only when every value in it is one. A `12.5%`, a `n/a` or a
number with a thousands separator in it keeps the whole column text; cast it in the query, as
`replace(share, '%', '')::DOUBLE`, or filter out what is not a number with
`TRY_CAST(amount AS DOUBLE)`.

#### Why does my SQLite query not take DuckDB's SQL?

A database is queried by SQLite itself, so its SQL is SQLite's: `strftime` for dates, no
`SUMMARIZE` or `PIVOT`, `LIMIT` and `OFFSET` as SQLite has them. That needs no DuckDB, so it
works in every build, and SQLite reads its own file best.

#### Can a query read other files or reach the network?

No. DuckDB is opened on this file alone: other files, globs, URLs and extensions are refused,
only one `SELECT` runs, so nothing is written to disk, and its settings are locked so a query
cannot change them. The release files also have no HTTP client in their DuckDB. A SQLite
database is opened read-only and unchanging, and `ATTACH`, writes and pragmas that set
something are refused. See [What a query can reach](#what-a-query-can-reach).

#### How do I stop a slow query?

Press **Esc**, or **Stop the query**, while it runs: its process is ended at once, and the status
line says *Query stopped*. Closing the preview, or moving to another file, stops it too.

#### Why did my query end with *Out of Memory Error*, or *without an answer*?

*Out of Memory Error* is DuckDB's: the query's data needed more than the 512 MB DuckDB may use
here, and nothing spills to disk. *Out of Memory Error: Allocation failure*, or *The query
ended without an answer*, is the system's: the query's process needed more than it may have in
all, 2 GB of memory (6 GB of address space on FreeBSD and NetBSD; [the table
above](#what-a-query-can-reach)). Long values are built whole before they are cut, so five
`repeat('x', 400000000)` in one row are too much. Or DuckDB failed on the file. Only
that process ends; Coxswain goes on. Make the query smaller: fewer columns, a `WHERE` first, a
`LIMIT`, or an aggregate instead of every row.

#### Why does the answer show only 100,000 rows?

That many rows (or two million cells, or 64 MB of text) are kept in memory and shown; the
status line says when more came. Narrow the query to see others, or sort it with `ORDER BY`.

#### Does the SQL tab change the file?

No. Only one `SELECT` runs (DuckDB's parser finds the statement, and anything else is refused
before it runs), so `COPY … TO`, `CREATE` and `INSERT` are refused, and DuckDB only reads the
file. A workbook is read by Coxswain and never opened by DuckDB at all. A SQLite database is
opened read-only and as unchanging, and SQLite refuses any statement that writes, so no byte
of it changes and no file is made beside it.

#### Does a query over a CSV see every row of the file?

Yes, each row of the table. A line between the rows that starts with `#` is a row like any other:
leave it out in the query, as in `SELECT * FROM data WHERE name NOT LIKE '#%'`.

What stands above the table is left out, so the header names the columns: a title, or comment lines
that start with `#`. The status line says how many: *lines above the table left out: 2*. A title
is a line of one field, or Excel's `sep=;`. A line of two or more fields is a row, so a title with
the table's separator in it (`Exported: Monday, 4 May` over a table with commas) names the columns
instead; take the comma out of it, or delete the line.

A `#` line with more than one field is the header when a name follows the `#` at once (`#id,name`),
also when the rows have fewer fields or more. It is a comment (`#version: 2, build 7`) when it has
fewer or more fields than the table and the next line of two fields or more without a `#` can name the
columns: as many fields as the table, each starting with a letter. So where the rows are text alone
and have another number of fields than a header such as `#id,name,note`, a query takes the first row
for the names, and the status line says that a line was left out. With a blank after the `#` it is a comment, but the
header (`# id, name`) when it stands right above rows with as many fields, or has more fields than
the rows and no other line below can name the columns. The preview's table has the same
header then; a title or a comment that it is not sure of it keeps, where a query leaves it out.

Where the rows have different numbers of fields, a short row's missing fields are NULL, and a
column past the header's is `column2`, `column3` and so on. If a row is wider than the header, a
title above it cannot be left out: it names the columns, and the header is the first row. With a
blank line at the top as well, DuckDB may refuse such a file; delete the blank line. DuckDB reads
files of uneven rows on one thread, so a very large one takes longer.

What DuckDB still finds out by itself, from the first 20,000 rows or so, is the separator, the
quotes, whether the first line is a header (in a file of numbers alone, every row as wide, it is a
row, and the columns are `column0`, `column1` and so on), and each column's type. A row with more
fields than all of those, or a text further down in a column of numbers, is refused with an error.

#### What if a column's values change further down in a CSV?

The column takes a type that holds them all. Where a decimal (`2.5`) comes after 20,000 rows of whole
numbers, the column is read as decimals (`DOUBLE`), or as text when one of its whole numbers has
more than 15 digits, which a decimal number cannot hold. A date with a time of day makes a column of
dates one of times (`TIMESTAMP`). A time zone among times without one, a code such as `00501` among
whole numbers, or a decimal among hexadecimal ones (`0x1E`) makes the column text. The query is then run a second time, after a look
through the whole file, so on a file of 1 GB it takes a few seconds more. Two limits are DuckDB's
own: a `DOUBLE` keeps about 15 digits, and a time six digits of a second.

#### Why does the status line say that Coxswain read my CSV?

Some of its lines end in LF (as on Unix) and some in CRLF (as on Windows), as when two programs
wrote to one file. DuckDB refuses most such files. When the line ends are all that is wrong with it,
Coxswain reads the file itself, as the preview does, into a table in memory, and DuckDB runs the
query on that. DuckDB still says whether the first row is a header and what the columns are called
(`column0`, `column1` where it is none), so a query reads as it would with one kind of line end. An
empty line is left out above the first row, and everywhere when the file has more than one column. A
title or comments above the table are left out where the preview leaves them out, and the status line
says how many lines.
A column takes a type when every value fits it, as in a [workbook](#workbooks); a day written as
`31/12/2026` stays text. The table must fit in the 512 MB DuckDB may use, so a file of a few hundred
megabytes ends with *Out of Memory Error*. The file itself is not changed.

A file that breaks other rules as well stays refused, with DuckDB's own error in the SQL tab: a quote
inside a field that is not quoted (`5" disk`), text after a closing quote, a line with more or fewer
fields, a carriage return alone, a zero byte, a value of more than 4,096 bytes, more than 4,096
columns, text that is not UTF-8, or a title above the table with a quote in it. So does one whose fields DuckDB parts at another character than
the preview, which goes by the first line: fields parted by `|`, or a `.csv` parted by tabs whose
first line has more commas inside quotes than tabs. Make the line ends one kind in an editor or with
`dos2unix`, and it is read as any other file.

#### Which files can I query?

Parquet (`.parquet`) and CSV or TSV text (`.csv`, `.tsv`), whose separator and header DuckDB
finds itself; workbooks (`.xlsx`, `.xlsm`, `.xlsb`, `.xls`, `.ods`); and SQLite databases. No
extension is downloaded for any of them: DuckDB has none, the workbook is read by Coxswain and
the database by SQLite, both built in. dBase tables show their rows as before, without SQL.

A Parquet or CSV file whose name holds `*`, `?` or `[` cannot be queried: DuckDB would read the
name as a pattern, so the SQL tab says so instead of answering. Rename the file, or query a
copy. In a folder's name those characters do no harm, and a workbook or database is not
affected. On Linux and the BSDs a path that is not valid UTF-8 is refused the same way, for every
kind of file, as DuckDB and SQLite would look for another name.

#### Why is there no SQL button?

That build of Coxswain has no DuckDB: the illumos build (DuckDB does not build there), the
OpenBSD port, pkgsrc, and `cargo install --locked coxswain` without `--features sql`. A Parquet, CSV or
workbook preview shows the file's rows as before, and a notice says so once; a SQLite database
has the button in every build. The release archives and
the packages listed under [What it needs](#what-it-needs) have it.

---
[← Previous: Data](data.md) · [Next: Cryptography bills of materials →](bom.md)
