[← README](../../README.md) · [Docs index](../README.md) · [The preview pane](README.md)

# Previews you work in

Some previews are more than a picture of the file: a table you sort and filter, a tree you open
branch by branch, steps or pages you go through, a board you pick squares on, buttons. Coxswain
draws these previews from a small set of parts (a list of lines, a table, a tree, a picture,
pages, steps, a grid, buttons, a choice), in your theme and with the same keys in both apps,
whether the preview is one of Coxswain's own or comes from a [plugin](../plugins/README.md).

Coxswain's previews move to this way of drawing one by one in coxswain 2.41.0; a preview's own
page says what it shows and which buttons it has. This page is about what all of them share.

<!-- screenshot: previews-blocks.png: the desktop app (Cyber) with a preview drawn in parts: a table with a sorted column and the cursor on a row, buttons with their keys, the focused part outlined -->

## Contents

- [Putting the focus in a preview](#putting-the-focus-in-a-preview)
- [Keys](#keys)
- [Buttons](#buttons)
- [Picking and questions](#picking-and-questions)
- [Links](#links)
- [Long lists, work going on, and a stopped preview](#long-lists-work-going-on-and-a-stopped-preview)
- [The two apps](#the-two-apps)
- [Questions](#questions)

## Putting the focus in a preview

In the desktop app, click into the preview pane. The part with the focus has a thin outline in
the theme's accent colour. While the preview has the focus it keeps its keys: the function keys
(**F1** to **F12**) still work as everywhere, and **Esc** gives the keys back to the panels (when
the preview is not asking a question).

## Keys

The keys are the same in every preview drawn in parts, and in both apps. F1 lists them under
**This preview** while the preview has the focus.

| Key | In a table, a tree, lines | In a grid | In steps or pages |
|---|---|---|---|
| **Tab** / **Shift+Tab** | The next or the previous part | The same | The same |
| **↑** **↓** | Move the cursor | Move the cursor | The previous or the next step or page |
| **←** **→** | Close or open the tree's branch under the cursor | Move the cursor | The previous or the next step or page |
| **Home** / **End** | The first or the last row | | The first or the last step or page |
| **Page Up** / **Page Down** | A screen up or down | | Ten steps, or one page |
| **Enter** | Pick the row or the node | Pick the square or the point | |
| **Esc** | No answer to the question; then the keys go back to the panels | The same | The same |

A click does what **Enter** does on a square, a point, a step or a picture's marked region; on a
row or a node, a click puts the cursor there and a double click picks it. A column's heading
sorts the table or tree by it; a second click sorts it the other way (▲ ▼ show which).

## Buttons

A preview's buttons sit in it, each with its key beside the label when it has one. A key a
preview suggests is used only when it is free in the preview: never one of the keys above, a
function key, **Space**, or the keys that copy and select. A button with a prompt (go to a page,
a new value) asks for its line in place: type it and press **Enter**, or **Esc** to leave it.

While the preview has the focus, its buttons are also:

- first in the action menu (**Shift+F10**), under **This preview**;
- first in the command list (**F9**), under **This preview**;
- in **F1**, under **This preview**, after its keys.

## Picking and questions

Picking is how anything in a preview is acted on, the same for every kind of file: pick a thing
(a row, a node, a piece on a board), and the preview marks it and marks where it can go; pick a
target, and the preview shows the result. When it needs to know more first (which piece a pawn
becomes, which of two records to keep), a small menu opens at the thing picked. Click an
option, or press **Esc** for none: the preview goes back to where it was before the pick.

The preview decides what can be picked and what is allowed; Coxswain only draws it.

## Links

A link in a preview that leads to a web address does not open at once: a small box shows the
whole address and asks **Open this address in your browser?**. Only **Open** sends it to your
browser; **Cancel** leaves it. Any other link stays inside the preview (a chapter, another page).

## Long lists, work going on, and a stopped preview

- **Long lists:** a table of a million rows or a tree of an archive costs what a screenful does.
  Only the rows on screen and a margin around them are read, in pieces, as you scroll; what was
  read is kept while the preview is open.
- **Work going on:** while a preview is still reading (a list filling, a page being made), its
  status line says **Reading…** and the preview updates by itself. A count still growing reads
  *at least 120*.
- **A stopped preview:** a preview from a plugin that passes one of its limits stops, and says
  why: *This preview stopped: …*, with **Open again**, which starts it again where you were.
  One left alone for five minutes stops too, without a word, and comes back where it was at
  your next key or scroll.

## The two apps

Both apps draw the same parts with the same keys, and the same buttons are in **Shift+F10**,
**F9** and **F1**. The desktop app draws pictures, sound, video and fonts with its own viewers;
it also has a sealed web view for the few previews that need one (a model's graph, a diagram).
The terminal app draws pictures where the terminal can show them, and otherwise from block
characters, as its [game boards](game-pieces.md) are.

There is nothing to set in `config.toml` for this.

## Questions

#### Why do the arrow keys not move the panel's cursor?

The preview has the focus. Press **Esc** (or click into a panel) to give the keys back to the
panels; the preview pane stays open.

#### Where are the preview's buttons when I use the keyboard?

While the preview has the focus, they are first in **Shift+F10** and **F9**, under **This
preview**, each with its key when it has one. **F1** lists them too.

#### Why does a button show no key?

The key the preview suggested is taken in the preview (an arrow, **Enter**, a function key), so
the button has none. Click it, or choose it in **Shift+F10** or **F9**.

#### Why does a link ask before it opens?

A preview may come from a plugin. A web address opens in your browser only after you have seen
it whole and said yes, so a link cannot pass for another one or send you somewhere unseen.

#### Can a preview change my file?

No. A preview only draws and answers what you pick. A change it proposes is shown as a
difference first, and is written only when you press **Save**.

---
[← Previous: The preview pane](README.md) · [Next: Text and code →](text-and-code.md)
