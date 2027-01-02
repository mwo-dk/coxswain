[← README](../../README.md) · [Docs index](../README.md) · [The preview pane](README.md)

# Previews in blocks

More and more previews are made of parts, which the app draws in its own theme with its own
keys: a table of rows, a tree, a board, pages, a list of steps, a picture, buttons and choices.
The same parts come from Coxswain's own previews, from bragd's games and from
[plugins](../plugins/README.md), so every preview made of them is used the same way. This page
says how, in both apps. No release has plugins yet: what this page says of them holds in a build
with `--features plugins`.

![The terminal app with build provenance in blocks, full screen: a note and buttons at the top, the Flow, Statement and JSON tabs, three tables side by side with the changed archive under the cursor in Outputs, its digests in the details below, and the key line at the bottom](../screenshots/tui-blocks.png)

## Contents

- [How to use it](#how-to-use-it)
- [The parts and how each looks](#the-parts-and-how-each-looks)
- [Keys](#keys)
- [Buttons, the menus and F1](#buttons-the-menus-and-f1)
- [Pick and ask](#pick-and-ask)
- [Only what is on screen is read](#only-what-is-on-screen-is-read)
- [Desktop app and terminal app](#desktop-app-and-terminal-app)
- [Questions](#questions)

## How to use it

1. Put the cursor on a file whose preview is made of blocks and press **F3** (the terminal
   app). The preview opens full screen, the file's name and the preview's title at the top,
   a line for what the preview says and a key line at the bottom.
2. The focus starts on the first part that moves with the arrows, past a row of tabs
   or a choice above it, so **↓** and **PgDn** scroll at once. Press **Tab** to move the focus
   to the next part, **Shift+Tab** to the one before. A part
   with a frame of its own shows the focus in the accent colour; a row of buttons, tabs or a
   choice shows it on the item under its cursor.
3. Move inside the part with the arrows, **PgUp**, **PgDn**, **Home** and **End**, and press
   **Enter** to pick what the cursor is on: a row, a tree node, a square, a page, a step.
4. **Esc** closes the preview and you are back in the panels (on a game, it first goes back to
   the table of games).

## The parts and how each looks

| Part | In the terminal app |
|---|---|
| Fields | Names in the faint colour, values beside them |
| Note | Short text, wrapped, in its styles (headings, links, warnings in the theme's colours) |
| Text | Numbered lines; code highlighted with the same grammars as the viewer; **→** and **←** scroll sideways, eight columns a press, up to the end of the longest line on screen |
| Bytes | A hex dump, 16 bytes a row with their offset and the printable characters; in a part narrower than a row **→** and **←** scroll sideways |
| Table | Column names in the header colour, `▲` or `▼` after the sorted one; the cursor row in the cursor colour; a hit in the search colour |
| Tree | Nodes with `▸` (closed) or `▾` (open), indented by level, columns on the right. A preview may open nodes and move the cursor itself, when it opens or when you go to something it names (a BOM's *→ DSA*) |
| Picture | Two pixels a cell in half blocks (`▀`); a picked part reversed, its tip under the picture. The arrows go from part to part, **Enter** picks one; the desktop app frames the part and says its tip on the line below |
| Pager | `‹ Page 3 of 12 ›`, and the page itself under it |
| Steps | Numbered steps, the current one marked |
| Board | Squares or points with their labels; chess pieces as figurines, draughts as `⛀` `⛂`; a board of points that is no xiangqi board as a Go board (lines, star points `╋`, stones `●`); any other piece as its name; the cursor square reversed, a selected one in the cursor colour, where it can go with `·` |
| Buttons | `[f] Flip` side by side, the key in brackets where it is free; one that cannot be used now is faint |
| Choice | Its label and every option, the chosen one marked |
| Tabs | The tab names on the first row, the shown one marked; **←** and **→** switch, past the last back to the first (a click in the desktop app too). The next file's tabs with the same names open on the one you chose last (a BOM's *Tree* or *Sunburst*), until you close the app |
| Sound, video, PDF, font | What it is, its kind and size: the desktop app plays or shows it |
| Web view | *Desktop app only* |

## Keys

| Key | What it does |
|---|---|
| **Tab** / **Shift+Tab** | The next or the previous part |
| **↑ ↓ ← →** | Move in the part: rows, nodes, squares, steps; what **←** **→** do depends on the part with the focus. In a table **←** **→** move it sideways a column at a time (the key line says so while a table has the focus; the desktop app also has **‹** **›** at the header's right end); in a text or a hex dump **←** **→** scroll long lines sideways (the key line says *← → Scroll long lines sideways* while lines are cut at the edge, once the lines on screen have been read; the desktop app also has a scroll bar under the lines, and the wheel turned sideways or with **Shift** scrolls them); in a tree **→** opens a node and **←** closes it or goes to its parent; in a pager **←** **→** turn the page; on a game's board **← →** step through the moves, **↑ ↓** go to another variation, **Home** and **End** to the start and the end |
| **PgUp** / **PgDn** | A screen up or down (a page in a pager). On a board with a cursor, the top or the bottom of its column, unless a button has the key |
| **Home** / **End** | The first or the last; on a board with a cursor, the ends of its row |
| **Enter** | Pick, open the link on the cursor's line, or press the button under the cursor. Some previews also follow the cursor in a table or tree as it rests a moment (a BOM's or provenance's details) |
| **Enter** on a line with parts to pick | Choose the first part (a log's value, a fold's **▸ +n**), shown underlined; **←** **→** choose another; **Enter** again picks it. The key line then says *Enter: Choose a part of the line to pick*. In the desktop app, click the part |
| **S** | In a table or tree: sort by the next column; again the other way |
| **/** | In a table that filters, or a text: filter, type, then **Enter**. A text then goes to the first line that matches, in every built-in preview: a *Source* tab, a file inside an archive, a game's moves and a BOM's details too |
| **N** / **Shift+N** | In a table that filters, or a text: the next or the previous row or line that matches |
| **G** | In text: go to a line. Type its number, then **Enter**: on the line above the key line in the terminal app, in a box above the lines in the desktop app; **Esc** drops it. A number past the last line goes to the last; one past the lines read so far, while the file is still read, says *Not found yet: the file is still being read*, and text that is no number says *Not found* on the status line. In the desktop app a text the preview wraps itself (a game's moves) scrolls to the line |
| **L** | In text: line numbers on or off. In the terminal app for every text of the preview, in the desktop app for the text with the focus |
| **W** | In text: wrap long lines on or off. The terminal app wraps a text of any length. The desktop app wraps a text of up to 2,000 lines, not a log shown in columns; otherwise the status line says why, and **←** **→** read the long lines. A followed log that grows past 2,000 lines unwraps and says so |
| **P** | In text, terminal app only: the file in your pager (`$PAGER`, else `less`), as the built-in viewer hands it over. The desktop app has no terminal to run a pager in: there **P** says so on the status line |
| **F4** | The file in your editor (the Edit key; **Shift+F4** the built-in editor); the preview is there again when it ends |
| **Esc** | Back, when one of the preview's buttons has **Esc** (a game's *Games*); else close (on a question: answer none) |
| **F1** | *This preview*: these keys and the preview's buttons |
| **Shift+F10** | The preview's buttons |
| **F9** | The preview's buttons, then every command |

**G**, **L**, **W**, **P** and **F4** are the built-in viewer's keys: a text that moves to the
blocks keeps them, in both apps but **P**, which is the terminal app's. **P** and **F4** need the preview's file to be one on disk; otherwise the
status line says the preview has none.

**Tab**, **Shift+Tab**, **Enter**, **Backspace**, the arrows, **Home**, **End**, **Esc** and
the function keys and the menu key are the preview's (or the app's) wherever the focus is.
**S**, **/**, **N**, **G**, **L**, **W**, **P**, **PgUp** and **PgDn** are a part's only where
it uses them, as the table above says: a button may have one of them too. Which one a press
reaches depends on the part with the focus: the part, when it uses the key; else the button. So
on a game, **S** saves the line and **PgDn** is the next game while the board has the focus, but
**PgDn** goes a screen down while the moves have it. F1's *This preview* says so in a line of
its own, and each button shows its key whichever part has the focus.

**Esc** goes back instead of closing when one of the preview's buttons has it: a game's *Games*
goes back to the table of games, and **Esc** on the table closes the preview. Only Coxswain's own
previews may give a button **Esc**; in a plugin's preview **Esc** always closes, so no plugin
can keep you in it.

## Buttons, the menus and F1

A preview's buttons are in the preview itself, and in two menus while it is open, so none is
reached only by a key:

- **Shift+F10** lists them, each with its key, under the title *This preview*.
- **F9** lists them first, then every command.
- While a text has the focus, both menus also list its own keys after the buttons: **G**, **L**
  and **W** in both apps, and **P** in the terminal app when the preview's file is on disk.
- **F1** opens *This preview*: the keys above under *Keys*, the buttons under *Buttons*, and
  *About previews in blocks*, which opens this feature in F1 → Features. **Enter** on a line
  runs it in the preview.

A button may say what it does: in the desktop app as its tooltip, in the terminal app on the
status line while the button has the cursor, and in both apps beside it in F1's *This
preview*.

A plugin's buttons carry its name first (*Rocket: Flip*), so one cannot pass for a command of
Coxswain's own. A button that needs a line of text (go to a page, a new value) asks for it on
the line above the key line; **Enter** sends it, **Esc** drops it.

## Pick and ask

Picking is how any thing in a preview is acted on, the same for every kind of file:

1. Move the cursor to a thing (a piece, a row, a node) and press **Enter**. The preview marks it
   selected and marks where it can go.
2. Move to a target and press **Enter** again. The preview shows the result, or asks a question
   first: which piece to promote to, which of two records to keep.
3. The question is a small dialog in the middle of the screen. **↑** and **↓** choose,
   **Enter** answers, **Esc** answers none and the preview goes back to how it was.

A preview that asks for a second file (an older bill of materials to compare with) asks for its
path on the line above the key line; **Enter** hands it over, **Esc** cancels. Both apps read the
path the same way: `~` is your home folder, a path that does not start at the root is taken
beside the file shown, and a path that is no file (a folder, a typo) is not handed over: the
status line says *No such file: …* and the line stays for you to put right, as it does for a
file the preview cannot use. The line starts as the file under the other panel's cursor. One of
Coxswain's own previews takes that file at once; a plugin's always asks first. A file that is
only in the cloud is never downloaded for this: the status line says it is online only.

A link in a text: **Enter** on its line follows it. A web address is shown whole, with who
gave it, and opens in your browser only after **Enter** or **Y**.

## Only what is on screen is read

A table of a million rows, a text of a gigabyte, a tree of an archive: the app asks the preview
for what is on screen and a screen before and after, and keeps it while you look. The desktop
app keeps the lines and rows of three screens either side; those further away are let go, and
asked for again when you scroll back to them. A line longer than 64 KB is cut there in both
apps, which **…** shows; a search shows what it finds past the cut too, with **…** where text is left out. The desktop app colours code off the window's own thread. A sort or a
filter gives the part a new revision, and the app asks again. Bytes and pictures of the file
are read by the app itself, only the range shown.

A plugin's preview that has done nothing for five minutes is stopped; the next key starts it
again where you were. One that passes a limit (time, memory) stops and says why, with *Open
again* (**Enter**, or in **Shift+F10**).

## Desktop app and terminal app

Both apps draw the same parts from the same preview, each in its own way: the desktop app with
the mouse too, the terminal app with the keys above. Pictures are drawn with kitty's graphics
protocol or sixel where the terminal shows pictures ([Which terminals show
pictures](game-pieces.md#pictures-where-the-terminal-shows-them)), and in half blocks elsewhere, so they
are coarse there; sound, video, PDF pages and font samples play or show
in the desktop app only, and a web view (Netron, draw.io) is desktop only too. The keys, the
texts and F1's entry are the same, but for **P** (the pager), which needs a terminal: the
desktop app's F1 does not list it.

In both apps a control character, or a mark that turns a line's reading direction round, shows as
`�`, so no text in a file can pass for another; the marks Persian and Hebrew need stay.

In the desktop app the preview stays in the preview pane:

- **Click** into the preview, or press **Shift+F3** (*Keys to the preview*, in **F9** too), to
  give it the keys; the part with the focus has a thin outline in the accent colour. **Esc**
  (when no question is open) gives the keys back to the panels and leaves the pane open, or first
  goes back where a button has **Esc** (a game to its table); **Shift+F3** gives them back too.
  The function keys work as everywhere.
- A web page in the preview (a plugin's own page, Netron, draw.io, a rendered document) takes
  every key once it has them. The line under it says so: *Shift+F3: the keys to this page and
  back · Esc: back to the panels*. **Esc** gives them back. In Netron, draw.io and a document it
  first goes to the page: when it closes something there (Netron's find bar, a draw.io dialog),
  the keys stay, and the next **Esc** gives them back. In a plugin's page **Esc** always gives
  them back: the app takes it before the page sees it, so no page can keep it. A plugin's page
  takes no keys and no clicks until you give it the keys: its first click, or **Shift+F3**, does
  that, and after **Esc** it waits for the next one, so its own script cannot take the keys back.
  A plugin's page that keeps taking the keys by itself (three times within five seconds, or five
  times since you last gave it the keys) is closed, and the preview says *This page kept taking
  the keys, so it was closed.* with **Open it again**. The function keys, the menu key and
  **Ctrl+Tab** are the app's in every web page: the app takes them before a plugin's page sees
  them, so **F1**, **F9** and **Shift+F10** work from inside it.
- A plugin's page runs in a web view of its own, laid over the preview pane (on FreeBSD, the
  other BSDs and Linux, the only systems that show plugins' pages), so a page that stops
  answering stops only itself: after ten seconds without an answer the app ends it, and the
  pane says *The plugin's page stopped answering and was closed.* with **Open it again**. Click
  it, or press **Shift+F3** and then **Enter** (the focus is on it already when the page had
  the keys). While a menu or a dialog of the app lies over the page, the page is hidden.
- **Click** a square, a point, a step or a marked part of a picture to pick it; a click on a row
  or a node puts the cursor there and a double click picks it; a column's heading sorts by it.
- A question opens as a small menu at the thing picked; click an option, or press **Esc** for
  none.
- A link's tooltip shows where it goes and its key: **Enter** on the link's line (in a text
  with a cursor), or on the link itself in a note or a rendered document, where **Tab** goes
  from link to link.
- A web address in a link is shown whole in a small box, *Open this address in your browser?*,
  with the focus on **Open** when the preview has the keys: **Enter** opens it (only after the
  key that asked was let go; in the terminal app, which cannot tell a held key from presses, after a
  short wait (an earlier press says *Not opened yet: press Enter again in a moment.*) and once the whole address is on screen: in a window too small for it the status line
  says *Enter opens nothing yet: enlarge the window to see the whole address.*), **Tab** moves between
  **Open** and **Cancel**, and **Esc** or **Cancel** leaves it; the keys stay with the box while
  it shows. The box shows the host (for a
  `mailto:` link, the recipients) in bold on a line of its own, in ASCII (a look-alike letter
  shows as `xn--…`), and the address below with every character that is not plain ASCII
  written as `%XX`, so no hidden or right-to-left mark can change what you read; **Open** opens
  just that. A web link that cannot be read, has a user name before the host
  (`https://bank.example@evil.example`), a host longer than 253 characters or is longer than
  2 KiB written so, does not open: the status line says *Link not opened: it has a user name
  before the host, or its host or address is too long.* Both apps follow the same rules
  (one rule in `coxswain-core`) for `http:`, `https:` and `mailto:` links, in any case of
  letters, and ask with the host on a line of its own. A `mailto:` link with anything but plain addresses, a subject and a body (no `cc`,
  `bcc` or attachment) does not open either.
- A preview from a plugin that stopped says *This preview stopped: …* with **Open again**.
- **Shift+F10** and **F9** list the preview's buttons first, under *This preview*, while the
  preview has the focus; **F1** lists its keys and buttons under *This preview*.

## Questions

#### How do I move between the parts of a preview?

**Tab** goes to the next part and **Shift+Tab** to the one before; the part with the focus is
marked (its frame in the accent colour, or the item under its cursor). The arrows, **PgUp**,
**PgDn**, **Home** and **End** move inside it, and **Enter** picks a row, a square or a step.

#### How do I get the keys into a web page in the preview, and out again?

Press **Shift+F3** (*Keys to the preview*), or click in the page: from then on it has every key.
**Esc** gives them back to the panels, and so does **Shift+F3** again; the line under the page
says both. In Netron, draw.io and a document, an **Esc** that closes something in the page (a
find bar, a dialog) only closes it; press **Esc** again to give the keys back. Rebind it as `focus_preview` in `[keys]`; inside a page it gives the keys back only
when it is a function key (with any modifier), as **Shift+F3** is, and **Esc** always does. The terminal app has no preview pane: its
previews take the keys when they open.

#### Where are a preview's buttons?

In the preview itself, and in **Shift+F10** and **F9** while it is open; a plugin's buttons
carry its name. **F1** in the preview lists them with their keys, beside the preview's own keys.

#### Why does a button show no key?

The key it suggests is one the preview keeps wherever the focus is (the arrows, **Tab**,
**Enter**, **Home**, **End**, and **Esc** in a plugin's preview) or the app's (the function
keys). Press it from **Shift+F10**, **F9** or **F1** instead, or move to it with **Tab** and the
arrows and press **Enter**.

#### Why does a button's key do something else?

The part with the focus uses that key itself: **S** sorts a table, **N** finds the next match,
**PgDn** goes a screen down in a list. Press **Tab** to a part that does not use it (a board,
the buttons) and press the key again, or press the button from **Shift+F10**, **F9** or **F1**.

#### Why does P not open my pager in the desktop app?

A pager (`less`, `$PAGER`) runs in a terminal, and the desktop app has none to run it in: **P**
there says so on the status line, and F1's *This preview* leaves it out. **G** (go to a line)
and **L** (line numbers) work in both apps, and are listed with **W** in **Shift+F10** and
**F9** under *This preview* while a text has the focus.

#### Why did a key not go to a slow preview?

In the terminal app a preview that takes a while to answer is marked *Working on …*, and the
keys go on to it, in the order typed. When eight of them are still waiting, the next is not
sent, so a burst of keys is not replayed for minutes: the status line says *The preview is
still busy with the keys before: press it again in a moment*. **Esc** and **Open again** too;
press it again once the preview has answered. A file you picked for the preview, or a change you
saved or discarded, always reaches it, however busy it is.

#### Why does a picture look coarse in the terminal app?

Each character cell draws two pixels, one above the other, in half blocks: it shows what the
picture is, not its detail. The desktop app shows the picture itself.

#### How do I read a line longer than the preview?

Give the text the focus (**Tab**, or a click in the desktop app), then press **→** to scroll the
lines sideways, eight columns a press, and **←** to go back; the key line says so while a line
on screen is cut at the edge. Or press **W** to wrap long lines, and **W** again to unwrap them.
In the terminal app a wrapped line taller than the part (a long paragraph) is read with **↓** and
**↑**, a row a press, or **PgDn** and **PgUp**; past its last row they go on to the next line.
The terminal app wraps a text of any length. In the desktop app the scroll bar under the lines
and the wheel turned sideways (or with **Shift**) scroll them too; it wraps a text of up to 2,000
lines and not a log in columns, and **W** says so on the status line otherwise.

#### Is a large file read whole when I open its preview?

No. Only the rows, lines, nodes or bytes on screen are asked for, with a screen's margin, and
asked again only when you move past them or the preview sorts or filters. What you scrolled
far past is let go, so scrolling through a log of gigabytes holds a few screens of it, not all.

---
[← Previous: Safety, speed and limits](safety.md) · [Next: Proposed changes →](proposed-edits.md)
