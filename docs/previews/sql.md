[← README](../../README.md) · [Docs index](../README.md) · [The preview pane](README.md)

# SQL over Parquet and CSV files

The preview of a Parquet, CSV or TSV file has an **SQL…** button: type a query and DuckDB,
built into Coxswain, runs it over the file. The file is the table `data`, so
`SELECT city, count(*) FROM data GROUP BY city` counts its rows by city. The answer opens in a
tab of its own, **SQL**, beside the file's own table, and can be sorted like it. Both apps have
it.

![The desktop app's preview pane on flights.parquet: the SQL… button above the tabs flights · 300, Schema and SQL · 3, the SQL tab open with a GROUP BY answer of three rows (pad, flights, fuel, top_km), and the status line The query gave 3 rows: they are in the SQL tab](../screenshots/gui-previews-sql.png)

## Contents

- [How to use it](#how-to-use-it)
- [What a query can reach](#what-a-query-can-reach)
- [What you see](#what-you-see)
- [What it needs](#what-it-needs)
- [In the terminal app](#in-the-terminal-app)
- [Questions](#questions)

## How to use it

1. Put the cursor on a `.parquet`, `.csv` or `.tsv` file and press **Space** (desktop app) or
   **F3**: its rows show as a [table](data.md#tables-every-row).
2. Press **Q**, or click **SQL…** above the tabs. The line asks for the query: *SQL over this
   file (the table data):*. It starts with the last query typed, at first
   `SELECT * FROM data LIMIT 100`.
3. Type the query and press **Enter**. While it runs, the status line says *Running the query…
   Esc stops it*, and the button is **Stop the query**.
4. The answer opens in the **SQL** tab, its row count in the tab's name (*SQL · 7*). Press **S**
   to sort it by the column under the cursor, as the file's own table.

| Key | Where | What it does |
|---|---|---|
| **Q** | A Parquet, CSV or TSV preview | Asks for a query (the **SQL…** button) |
| **Enter** | The query line | Runs it |
| **Esc** | While a query runs | Stops it at once (the **Stop the query** button) |
| **Esc** | The query line | Leaves the line, runs nothing |
| **S** | The SQL tab | Sorts the answer by the column under the cursor |
| **← →** | The tabs | The file's table, its schema, the SQL tab |

The button is in the action menu (**Shift+F10**), the F9 command list and F1's *This preview*
while the preview has the focus, with its key. Any SQL DuckDB knows can be used: `SELECT` with
`WHERE`, `GROUP BY`, joins of `data` with itself, window functions, `DESCRIBE data`,
`SUMMARIZE data`, `FROM data`. One query at a time: DuckDB's own parser must find exactly one
statement in it, and a `SELECT` once prepared, or nothing runs. A second statement says *One
statement at a time*; `COPY`, `SET`, `CREATE` or `ATTACH` says *Only a query that reads can
run*. A `;` at the end is left out. `PIVOT` needs its columns named with `IN`, as in
`PIVOT data ON city IN ('Oslo', 'Rome') USING sum(score)`: without the list, DuckDB would first
run a query of its own to find them, which is a second statement.

## What a query can reach

This file and nothing else. Each query runs in a process of its own: the app starts itself
again to run it (as it does to draw a plugin's picture), and that process opens DuckDB by one
function in `coxswain-core` (`sql::open`), which sets, before the query runs:

| Setting | So that |
|---|---|
| `allowed_paths` is this file, `enable_external_access` off | No other file, folder, glob or URL can be read, and `ATTACH` and `EXPORT DATABASE` are refused |
| DuckDB's parser must find one statement, a `SELECT` once prepared; then it is handed to `query()` as one string | Only one `SELECT` runs: `COPY … TO` (which could otherwise write over this very file), `SET` and a second statement are refused before anything runs, whatever `)`, `;` or quotes the query holds |
| Each value is cut to 201 characters inside DuckDB | A long value is never handed over whole |
| `autoinstall_known_extensions`, `autoload_known_extensions` and `allow_community_extensions` off | No extension is installed or loaded |
| `temp_directory` empty | Nothing spills to disk |
| `memory_limit` 512 MB, at most four threads | A query whose data needs more ends with *Out of Memory Error* |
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
of DuckDB, on a damaged or crafted file, ends that process only, and the SQL tab says so.

The DuckDB built into Coxswain's release files and packages also has no HTTP client and no
installer of extensions: they are left out of the program when it is built, so no query can
reach the network whatever its settings say. A query that tries gets DuckDB's error, in the SQL
tab and the status line. A build from crates.io with `--features sql` has DuckDB as published,
with both, and relies on the settings above alone.

## What you see

- Above the tabs: **SQL…** (key **Q**), or **Stop the query** (key **Esc**) while one runs.
- The **SQL** tab, last among the tabs. Before the first query it says what to press; after a
  query it holds the answer as a table, its columns named as the query names them, empty cells
  for NULL. A value longer than 200 characters is cut with **…**. A mistake (a misspelt column,
  a syntax error) is shown in red in its place, in DuckDB's words.
- The status line: *The query gave 7 rows: they are in the SQL tab*. An answer of more than
  100,000 rows, more than two million cells or more than 64 MB of text keeps the first ones and
  says so: *The query gave more rows than are kept*. Add a `LIMIT` or a `WHERE` to see the rest.

## What it needs

Nothing to install: DuckDB is in the release files and packages (the archives and installers
on GitHub, the FreeBSD port and `pkg`, Flatpak, Nix, Termux, Homebrew, WinGet). It is a cargo feature, `sql`, off by default,
because DuckDB adds about 45 MB to each program and half an hour to a build from scratch. So these
build without it, and their Parquet or CSV preview has no **SQL…** button, with a notice once
that SQL is not in that build:

- the FreeBSD port built with its `SQL` option off (`make config`, or
  `sysutils_coxswain_UNSET+=SQL` in `/etc/make.conf`), for a machine with less than about 8 GB of
  memory: [FreeBSD](../systems/freebsd.md#building-from-source);
- the OpenBSD port and pkgsrc on NetBSD, which build the crates.io release, where DuckDB does not
  build on those systems yet;
- the illumos build, because DuckDB does not build there;
- `cargo install coxswain` and a build from a clone, unless given `--features sql`
  (`cargo install coxswain --features sql`; the desktop app: `-F coxswain-gui/sql`). On OpenBSD
  and NetBSD `cargo install coxswain --features sql` fails: it builds DuckDB as published, which
  does not compile there yet. A build from a clone (or the release archive's source) works, as
  it carries the fix.

## In the terminal app

The same button, keys and tab, in the [full-screen preview](blocks.md) **F3** opens. The query
is typed on the bottom line, as a filter is. The desktop app shows the button and the tab in
the preview pane, the query in a line under the button, with the button's tooltip saying what
it does.

## Questions

#### How do I run a query?

Preview a Parquet, CSV or TSV file (**Space** or **F3**), press **Q** or click **SQL…**, type the
query and press **Enter**. The file is the table `data`. The answer opens in the **SQL** tab.

#### Can a query read other files or reach the network?

No. DuckDB is opened on this file alone: other files, globs, URLs and extensions are refused,
only one `SELECT` runs, so nothing is written to disk, and its settings are locked so a query
cannot change them. The release files also have no HTTP client in their DuckDB. See [What a query can reach](#what-a-query-can-reach).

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
file.

#### Which files can I query?

Parquet (`.parquet`) and CSV or TSV text (`.csv`, `.tsv`), whose separator and header DuckDB
finds itself. SQLite databases, dBase tables and workbooks show their tables as before, without
SQL.

A file whose name holds `*`, `?` or `[` cannot be queried: DuckDB would read the name as a
pattern, so the SQL tab says so instead of answering. Rename the file, or query a copy. In a
folder's name those characters do no harm. On Linux and the BSDs a path that is not valid UTF-8 is refused the same way, as DuckDB
would look for another name.

#### Why is there no SQL button?

That build of Coxswain has no DuckDB: the illumos build (DuckDB does not build there), the
OpenBSD port, pkgsrc, and `cargo install coxswain` without `--features sql`. The
preview shows the file's rows as before, and a notice says so once. The release archives and
the packages listed under [What it needs](#what-it-needs) have it.

---
[← Previous: Data](data.md) · [Next: Cryptography bills of materials →](bom.md)
