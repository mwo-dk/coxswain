[← README](../../README.md) · [Docs index](../README.md) · [The preview pane](README.md)

# Text and code

Source code, config files and plain text show highlighted in the current theme's colours;
Markdown shows rendered, with Mermaid diagrams and typeset math; a file git sees as changed can
show its diff. Use it to read a file without opening an editor.

![Four previews: a calendar, the git diff of main.rs with removed lines red and added lines green, a log file coloured by level, and the first chapter of an EPUB book](../screenshots/gui-previews-more.png)
*main.rs with **Diff** on, and launch.log with its WARN and ERROR lines coloured.*

## Contents

- [How to use it](#how-to-use-it)
- [Formats](#formats)
  - [Languages](#languages)
  - [Markdown](#markdown)
  - [The git diff](#the-git-diff)
- [What you see](#what-you-see)
- [Settings and config.toml](#settings-and-configtoml)
- [In the terminal app](#in-the-terminal-app)
- [Questions](#questions)

## How to use it

1. Put the cursor on the file and press **Space** or **F3** to open the pane.
2. For Markdown, choose **Rendered** or **Source** at the top right.
3. For a file git shows as changed (a coloured git glyph in the panel), choose **File** or
   **Diff**.
4. **Enter** opens the file in its program, **F4** in your editor.

| Key | Desktop app | Terminal app |
|---|---|---|
| **Space** / **F3** | Shows or hides the pane | **F3** opens the file in the [built-in viewer](../commands/view-and-edit.md#the-built-in-viewer), full screen; Markdown as its [rendered preview](#markdown) |
| **F4** | Opens the file in your editor | The same |
| **Enter** | Opens the file in its program | The same |

## Formats

| Files | Preview |
|---|---|
| Source code, config, plain text | Highlighted by [highlight.js](https://highlightjs.org/): all of its 190-odd languages, and five more grammars for what it lacks (COBOL, Zig, Svelte, Terraform/HCL, Solidity). See [Languages](#languages). Colours come from the theme, so every [theme](../customise/themes.md) matches |
| `.log`, JSON Lines | Every line, read a screen at a time, coloured by level, followed, filtered, its fields as columns. See [Logs](logs.md) |
| Binary files | A hex dump of the whole file: offset, 16 bytes in hex, and the printable characters, read a screen at a time. A local model (`.gguf`, `.safetensors`, `.pt` …) shows its facts instead ([Your local models](../files/local-models.md#the-facts)) |
| Encodings | UTF-8 (with or without a byte order mark), UTF-16 with its byte order mark, and anything else read as Windows-1252 (Latin-1 with Windows's curly quotes, dashes and €), so a file from an old Windows machine keeps its accented letters |
| `.md`, `.markdown` | Rendered by [marked](https://marked.js.org/); ```` ```mermaid ```` blocks drawn as diagrams by [Mermaid](https://mermaid.js.org/); `$…$`, `$$…$$`, `\(…\)` and `\[…\]` typeset by [KaTeX](https://katex.org/) |

A file counts as binary when its first 8 KB hold a zero byte (UTF-16, which has one in nearly
every character, is told apart by its byte order mark). Anything the app has no special
view for is shown as text or hex, so every file has a preview.

### Languages

The language is picked the same way in both apps, by one table in `coxswain-core`
(`code::language`):

1. **The whole name**: `Makefile`, `Dockerfile`, `CMakeLists.txt`, `Gemfile`, `PKGBUILD`,
   `.bashrc`, `.vimrc`, `nginx.conf` …
2. **The extension**. Old ones are known too:

   | Language | Extensions |
   |---|---|
   | COBOL | `.cob` `.cbl` `.cpy` |
   | Fortran | `.f` `.for` `.f77` `.f90` `.f95` `.f03` `.f08` |
   | Pascal and Delphi | `.pas` `.pp` `.dpr` `.dpk` `.lpr` |
   | BASIC, QuickBASIC, Visual Basic | `.bas` `.bi` `.vb` `.vbs` |
   | Assembly (x86, ARM, MIPS) | `.asm` `.nasm` `.s` `.inc` |
   | DOS batch | `.bat` `.cmd` |
   | Modula-2 | `.mod` `.def` (with Pascal's colours: highlight.js has no Modula-2) |
   | Lisp, Scheme | `.lisp` `.lsp` `.cl` `.el`, `.scm` `.ss` `.rkt` |
   | Erlang, Elixir, Haskell, OCaml, F# | `.erl` `.ex` `.exs` `.hs` `.ml` `.fs` `.fsx` |
   | Prolog, Smalltalk, Tcl | `.pro` `.pl`, `.st`, `.tcl` |
   | VHDL, Verilog, SystemVerilog, Coq | `.vhd` `.vhdl`, `.v` `.sv` |
   | AppleScript, AutoHotkey | `.applescript`, `.ahk` |

3. **What the file says**, where two languages share an extension: `.mod` is Modula-2 when it
   holds `MODULE` (a tracker module is binary and shows as hex); `.pro` is Prolog unless it
   reads like a Qt project; `.v` is Coq when it has `Theorem`, `Proof.` or `Require Import`,
   else Verilog; `.s` is ARM, MIPS or x86 assembly by its registers; `.inc` is PHP, Pascal or
   assembly; `.m` Objective-C or MATLAB; `.pl` Perl or Prolog; `.pp` Pascal or Puppet; `.fs`
   F# or a GLSL shader; `.bas` line-numbered BASIC or Visual Basic.
4. **The first line**: `#!/usr/bin/env python3`, `#!/bin/sh`, `<?php`, `<?xml`.

A file none of these name is guessed by highlight.js among its common languages (about 36),
so a guess stays quick. Only the grammar a file needs is loaded, the
first time it is needed, so the app starts as fast as before.

No grammar with a licence we may ship exists for REXX, PL/I (both GPL-3.0) or Clipper and
dBase (`.prg`), so those show plain or guessed.

The search store reads the code endings above as code too (its passages keep their lines and
are cut at items, [Search by meaning](../search/meaning.md)). A store from before this version
reads the files with these endings again, once, and only those.

### Markdown

The rendered view is the default; **Source** shows the Markdown itself, highlighted. Math is
typeset only when the file holds a `$`, `\(` or `\[`, so plain notes load quickly. A mistake in
a formula shows the formula in red instead of stopping the page. A formula's own commands
(`\def`, `\newcommand`) work inside that formula, up to
[a limit](#why-does-my-formula-show-in-red-as-its-latex). A Mermaid block that does not
parse shows Mermaid's error in its place. The diagrams take the theme's colours: green in
Cyber, grey in Windows 95. The whole result is cleaned by DOMPurify, so no script in a
Markdown file runs, and it is drawn in a [sealed web view](safety.md#sealed-web-views) that
loads nothing from the web. Pictures beside the file show.

In the terminal app **F3** on a Markdown file opens it drawn, full screen in
[blocks](blocks.md): headings bold, lists with bullets, tables as rows of cells, code in its own
colour, links underlined (**Enter** on one asks before it opens in your browser); **Tab** moves
to the *Source* tab, the Markdown highlighted. Mermaid blocks and math stay as their text
there. A paragraph taller than the screen scrolls a row a press with **↓** and **↑**. **/** searches the tab that has the focus: type, then **Enter** goes to the first line that
matches and marks what was found, **n** and **Shift+N** to the next and the one before. A drawn
paragraph is one line, so **n** goes from paragraph to paragraph. AsciiDoc, HTML, Word and
notebook files open and are searched the same way.

![the terminal app (Classic blue) with architecture.md full screen after F3: the heading Launch sequence in bold, the tabs Rendered and Source, the mermaid block as code, the key line at the bottom (scene tui-markdown.png in scenes.py)](../screenshots/tui-markdown.png)

### The git diff

**Diff** shows `git diff HEAD` for the file: staged and unstaged changes together, added lines
green, removed lines red. It is offered for files that are modified, staged, renamed, deleted
or conflicted, not for untracked or ignored ones. A file whose changes cancel out shows
*(no changes against HEAD)*. See [Git in the panels](../panels/git.md).

## What you see

- The text, with the language's colours and line numbers, in the pane's monospace font. Every
  line of it, whatever its size: only the lines on screen are read, as in a [log](logs.md).
- Files up to 16 MB are highlighted, a few hundred lines at a time; larger ones stay plain.
- A button above the lines: **Show only lines with** (**&**), the same as for a log. A plain
  text that is not code also has **Follow** (**F**) and **Stop at errors** (**E**); source code
  does not grow as a log does, so it has neither. They are also in the action menu
  (**Shift+F10**) and **F9** while the preview has the focus. **/** searches, **n** goes to the
  next line found.
- The status line under the lines names the language (*Python*, *Rust*, *x86 assembly*) and the
  count of lines; a text in no language says *plain text*.

![The desktop app in the Nord theme previewing a COBOL program: the button Show only lines with above its 18 numbered lines, the comment in italics, the level numbers and the PIC sizes each in their own colour, and the status line COBOL · 18 lines](../screenshots/gui-preview-cobol.png)
- A hex dump in place of text for binary files: the whole file, read 16 bytes a row where you
  scroll (**End** goes to its last bytes). A local model's file shows its facts, not hex ([Your local models](../files/local-models.md)).

## Settings and config.toml

None of its own. The colours follow the [theme](../customise/themes.md); the monospace font is
`[gui] mono_font` ([Glyphs and fonts](../customise/glyphs-and-fonts.md)). **Rendered / Source**
and **File / Diff** are remembered in the session, not in `config.toml`.

## In the terminal app

There is no preview pane, because the terminal draws character cells only. **F3** opens the
file full screen in the [built-in viewer](../commands/view-and-edit.md#the-built-in-viewer),
highlighted in the theme's colours: each kind of token takes the same theme colour as in the
desktop app (keywords the symlink colour, strings the git-added green, comments the hidden
colour, numbers the search-hit colour), from one table in `coxswain-core`
(`view::TOKENS`). Its grammars are [syntect](https://github.com/trishume/syntect)'s and
[two-face](https://codeberg.org/CosmicHarper/two-face)'s (bat's, about 200), picked by the same
table as the desktop app's. It has none for BASIC and Visual Basic, PowerShell, Prolog,
Coq, Smalltalk, AutoHotkey and ARM or MIPS assembly, so those show plain there.

It reads a file of any size: a 50 MB log opens at once, and only the lines on the screen are
read. Over 16 MB it shows the text without colours. Binary files show as the same hex dump as in
the desktop app, all of the file. Both apps open the file through one text preview in
`coxswain-core` (`preview::text`), so a file is read, told apart as text or bytes, and its log
keys work the same in both.

Set `viewer` in `config.toml` to use another program on **F3**, as before; **p** in the viewer
hands the file to `$PAGER` (else `less`). **F4** opens it in `$VISUAL` / `$EDITOR` (or
`editor`, else the [built-in editor](../commands/editor.md)), and **Shift+F4** always in the
built-in one. For a diff, type `git diff HEAD -- file` on the command line.
See [View and edit](../commands/view-and-edit.md).

## Questions

#### Space types a space in the command line instead of opening the preview.

When the command line has text, **Space** belongs to it. Press **Esc** to clear the line, or
use **F3**, which always toggles the pane.

#### Why is a large file shown without colours?

A file over 16 MB is read for its lines, not its syntax, so it stays plain; both apps show all of
it, a screen at a time. A log is coloured by its levels instead of a grammar. In the desktop app
a comment that starts a few hundred lines above the screen may show as code: the lines are
highlighted a few hundred at a time.

#### Why is my text file shown as a hex dump?

Its first 8 KB contain a zero byte, which is how the pane tells binary from text. A UTF-16 file
is read as text only when it starts with its byte order mark; one without shows as hex.

#### Do pictures in my Markdown show?

A picture from the web (`![](https://…)`) is left out: the preview loads nothing from the web,
so a file cannot report that it was opened. A picture given by a path next to the file
(`![](figures/plot.png)`) shows, from the file's folder and below; one above it (`../img.png`)
or in a hidden folder does not.

#### Why does my formula show in red as its LaTeX?

Hold the pointer over it to see why. One of three things:

- **A mistake KaTeX cannot read past**, such as a brace that is never closed. A command it does
  not know turns only that command red, with no reason given: `$y+\foo$` is drawn with `\foo` in
  red. That is also what a command defined in another formula looks like. Each formula stands
  alone, so put the `\newcommand` in the formula that uses it.
- **Its own commands bring too much.** A long command used hundreds of times makes a formula of a
  few lines into one of hundreds of thousands of symbols, which would freeze the window for
  minutes. So each use of a command the formula defines is counted, with all it writes out and
  its arguments: at most 10,000 letters and KaTeX commands in one formula, and 50,000 in all the
  formulas of a document (or a notebook) together. What KaTeX's own commands bring is not
  counted. Hundreds of formulas that each repeat five or ten short definitions stay below it.
- **It is too long:** over 10,000 characters as written, or past the first 200,000 characters of
  formulas in the document. An accent counts as ten characters,
  since KaTeX stacks it on the letter.

The rest of the document is drawn as usual. A formula in a Mermaid label (`$$x^2$$`) is not typeset, in a
flowchart or a sequence diagram: the label shows `$$x^2$$` as written, as it did with Mermaid 12.

#### Why is there no Diff button on a new file?

Git has no earlier version of an untracked file to compare against. Once you `git add` it,
**Diff** appears and shows the whole file as added.

#### Which languages are highlighted?

About 200, old ones too: COBOL, Fortran, Pascal, BASIC, assembly, VHDL and Verilog among them
([Languages](#languages)). The terminal app's viewer has no grammar for a few
(PowerShell, Visual Basic, Prolog) and shows those plain. Where two languages share an ending
(`.mod`, `.pro`, `.v`), the file's text decides.

#### The language is guessed wrong.

The name and the extension decide, then the first line (`#!…`); a file none of them name is
guessed by highlight.js from its content, which can miss on short files. Give the file its
usual extension, or a `#!` line for a script.

#### My `.mod` file shows as hex, not Modula-2.

It holds a zero byte in its first 8 KB, so it is binary: most likely a tracker music module
(`M.K.` at byte 1080). A Modula-2 `.mod` is text and is highlighted.

#### Can I choose Source by default?

Yes: press **Source** once. The choice sticks for every Markdown, HTML, diagram and data file
until you press **Rendered** (or **Tree**) again, also after a restart.

---
[← Previous: The preview pane](README.md) · [Next: Logs: follow, filter, columns →](logs.md)
