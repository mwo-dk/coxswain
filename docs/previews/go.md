[← README](../../README.md) · [Docs index](../README.md) · [The preview pane](README.md)

# Go games

An **SGF** file holds Go games: who played, their ranks, the komi and handicap, the result,
and every move, often with variations and comments. Coxswain shows a file of several games as
a **list of games**, and each game as a **board with its stones**, stepped through move by move:
the stones each move takes are taken off, as the rules say. Both apps have it, on the preview
blocks ([The preview blocks](blocks.md)). You can place stones of your own to try a line: each is
checked by the rules, and nothing is written to the file. Coxswain does not score.

![Honinbo Shusaku against Gennan Inseki, 1846, in the desktop app's window (Alt+K), on the preview blocks: the 19×19 board in the Nord theme's colours at move 117, the last stone ringed, beside it the heading (players, komi, the move, the stones taken), the moves and the buttons](../screenshots/gui-go.png)

![the terminal app's Go preview in Classic blue: the same game at move 127, the board drawn with box lines and ● stones, the last one ◉, coordinates around it, the heading, moves and comment beside it](../screenshots/tui-go.png)

![the terminal app's Go preview on a taller window: a 9×9 game with its stones as round discs drawn from block characters on the lines, the last one with a red dot](../screenshots/tui-go-stones.png)

- [Using it](#using-it)
- [The list of games](#the-list-of-games)
- [A game on the board](#a-game-on-the-board)
- [Variations and comments](#variations-and-comments)
- [Placing stones](#placing-stones)
- [Finding games](#finding-games)
- [Files it reads](#files-it-reads)
- [Settings and config.toml](#settings-and-configtoml)
- [Questions](#questions)

## Using it

**Desktop app.** Put the cursor on a `.sgf` file and the preview pane (**Space**) shows its
games, or its board when the file has one game. **Enter**, a double-click, **⤢** at the top right, **Alt+K** or *Open
games* in the action menu (**Shift+F10**) and the command list (**F9**) open it in a window of
its own; **Esc** on the list closes that window.

**Terminal app.** **Enter**, **F3** or **Alt+K** on the file opens it full screen; so does *Open games* in
the action menu (**Shift+F10**) and **F9**. **Esc** on the list closes it.

The list, the board, the moves and the buttons are blocks: **Tab** and **Shift+Tab** move between
them, and a click on one gives it the keys. **F1** → *This preview* lists the keys of the block
you are on and the buttons' keys.

It is the same action as for [chess games](chess.md): while the cursor is on it the command line (the status bar in the desktop app) says *Enter: Open games*, and the first few times the cursor rests on
an SGF file, the status line says *Alt+K opens its games: a table, then a board with every
move*. **F1** → *Features* → *Go games* has the keys and the questions below.

## The list of games

A file of more than one game opens on its list; a file of one game opens on its board at once.
The list fills while the file is read, game by game, never the whole file at once: the line
on the status line says *Games: 1,234 of 1,234 · reading, 40 %* until it is done, and you can
open a game before then. Both apps fetch only the rows in view and the next ones as you scroll,
so a list of 100,000 games opens and scrolls as quickly as one of ten. A file with none says *No
games in this file*.

| Column | What it shows |
|---|---|
| **#** | The game's place in the file |
| **Black**, **White** and their **Rank** | The players and their ranks (`PB`, `PW`, `BR`, `WR`); Black first, who plays first |
| **Result** | As the file writes it: `B+R` (Black won by resignation), `W+3.5`, `0` (a draw) … |
| **Event**, **Date** | `EV` with the game's own name (`GN`); `DT` |
| **Board** | `19`, `13`, `9`, or `19×13` for one that is not square |
| **Komi**, **Handicap** | `KM` and `HA` |
| **Moves** | How many moves the main line has |

**Opening a game.** **Enter** or a click on its row, in both apps; in the desktop app's preview
pane click the list first. **↑** and **↓** move the cursor, **PgUp**, **PgDn**, **Home** and
**End** further.

## A game on the board

The board shows the position after the move you are on. Stones are black and white; the last
stone played has a ring in the desktop app and is ◉ in the terminal app. Where the window has
room for points of three rows (a 9×9 board in about 34 rows and 120 columns, a 19×19 one in
about 64 rows and 200 columns), the
terminal app draws each stone as a round disc of block characters on the lines, the last one
with a red dot, and where the terminal shows pictures the desktop app's stones themselves
([Game pieces in the terminal](game-pieces.md)). The star points are
drawn on square boards from 7×7: four corner points on 7×7 and 11×11, those and the centre on 9×9
and 13×13, and nine points on 19×19 and other boards larger than 13. Columns are lettered A to
T without I, rows numbered from the bottom, as Go players write them (`Q16`); a board wider than
25 columns numbers its columns too (`27-3`).

Beside the board: the players with their ranks and the result, the game's name, event, round,
place and date, the board size, komi, handicap and rules, then the move you are on, *37 ● Q16
(move 37 of 211)*, whose turn it is, and *Stones taken: Black 3 · White 2*. Before the first
move it says *Before the first move*; a pass is written *pass*. The status line says *Game 2 of
7*. Under the heading, the moves of the line are a list, the one shown marked: a click or
**Enter** on one goes to it.

The board has the keys when a game opens. They are the same in both apps:

| Key | What it does |
|---|---|
| **→** / **←** | Next / previous move |
| **↓** / **↑** | The other variations of this move, and back |
| **Home** / **End** | The start / the last move of the line |
| **PgDn** / **PgUp** | The next / previous game of the file (**Next game**, **Previous game**) |
| **Esc** | Back to the list (**Games**); in a file of one game it closes the view |
| **Space** or **Enter** | **Place stones** ([Placing stones](#placing-stones)) |

The buttons under the moves do the same with a click.

**Captures.** A stone played takes off every stone of the other colour left without a
liberty, and counts them for its side. A stone that takes nothing and has no liberty itself is
a suicide, which some rules allow: it goes, and counts for the other side. Set-up stones
(`AB`, `AW`, `AE`: handicap stones, a problem's position) are put on the board as they are,
without taking anything. With a handicap set up, White plays first.

## Variations and comments

Where more than one move goes on from the position, the board marks them **A**, **B**, … in red
on their points, and *Variations:* lists them as a choice, *A 38 ○ R3*, *B 38 ○ Q4*: picking one
shows it. **→** follows the first, the main line. On a move that has others instead of it, a
second choice says *Variation 2 of 3* and lists them; **↓** and **↑** on the board go from one
to the next, and picking one there shows it.

![a life-and-death problem in the desktop app on the preview blocks: set-up stones in the top-left corner, the three first moves marked A, B and C in red on their points, and the Variations: choice with A 1 ● C19, B 1 ● D19 and C 1 ● B17 beside the board, under the comment Elementary](../screenshots/gui-go-variations.png)

A node's comment (`C`) is shown under the facts, in italics, with its line breaks; its name
(`N`), such as *Correct* or *Joseki A*, in bold above it.

## Placing stones

To try a line of your own, place stones on the board. A click on an empty point plays a stone
there for the side to move, in both apps. With the keys: **Place stones** (**Space**, or
**Enter** on the board) gives the board a cursor; the status line says *Placing stones: the
arrows move, Enter places a stone, Esc is done*. The arrows move the cursor, **Enter** places a
stone, and **Done** (**Esc**) gives the arrows back to stepping.

A stone is placed only where the rules allow it: on an empty point, with a liberty once the
stones it takes are off, and not retaking a ko at once. Anywhere else the status line says *A
stone cannot be placed there*. A stone placed takes stones as a move in the file does. It goes
on as a new variation of the move you are on, or follows the file's own move when that is the
same, so **↓** and **↑** reach it like any other. Nothing is saved: the file is unchanged, and
your stones are gone when the game is opened again.

## Finding games

The search store reads an SGF file as a line per game: the players with their ranks, the
game's name, event, round, place, date and result. So **Find** (**Ctrl+F**) finds a game by a
player's name or a tournament (`Shusaku`, `Honinbo`). A hit opens that game: in the desktop app
on the board in the preview pane, in the terminal app full screen. The moves and comments
are not in the store. In a large file the game is looked for while the list of games shows,
which takes a moment: the status line says *Finding the game of the hit… Esc stops*
meanwhile, and **Stop** (**Esc**) stops the looking and leaves the list open.

A store made before this release reads every `.sgf` file again once, for this: only `.sgf`
files, nothing else. An SGF file larger than *Largest file read (MB)* (`[search]
text_max_size`) is not read for Find; of a smaller one the store keeps up to 4 MB of lines.

## Files it reads

| Ending | What |
|---|---|
| `.sgf` | Go games in SGF (FF[1] to FF[4]): one game or a collection of many, variations, comments, set-up stones, passes (`[]`, and `[tt]` on boards up to 19×19), move numbers (`MN`), whose turn (`PL`), boards from 1×1 to 52×52, square or not (`SZ[19:13]`). Text in UTF-8, or in the charset the file names (`CA[GB2312]`, `CA[Shift_JIS]`, `CA[ISO-8859-1]` …), else Windows-1252 (a value in UTF-8 with a broken character stays UTF-8) |

Games of other kinds in SGF (`GM` other than 1) are shown on the same board. Marks drawn on the
board in a file (triangles, labels, territory) are not shown.

Broken games are read as far as they go; nothing in a file can stop the app, and no nesting of
variations, however deep, can run it out of stack. A file's first 100,000 games are listed,
whatever its size (past 100,000 games the status line adds *the first … games only: the
file has more than Coxswain reads*); one game is read up to 64 MB and 250,000 moves with its
variations and 250,000 set-up stones, a comment up to 64 KB; past that the status line
says *Only the first … moves and variations: the game has more than Coxswain reads*.

## Settings and config.toml

*Settings → Games → Board → Chess board* sets the board's colour in both apps: from the theme
(`theme`, the default) or the wood of a tournament board (`green`, `brown`), as for chess.
*Game pieces in the terminal* sets how the terminal app draws the stones, as the other games'
pieces ([Game pieces in the terminal](game-pieces.md#the-setting)).

| Setting | `config.toml` | Values |
|---|---|---|
| *Chess board* | `[chess] board` | `theme` (default), `green`, `brown` |
| *Game pieces in the terminal* | `[chess] pieces` | `auto` (default), `pictures`, `octants`, `sextants`, `quadrants`, `halves`, `figurines` |

## Questions

#### Does it score the game or check the rules?

It does not score: it shows the result the file gives. It plays the file's moves as the file
has them, taking off stones left without liberties; a move onto a point already taken is shown
as the file has it. A stone you place is checked: not on a stone, not without liberties, not
retaking a ko ([Placing stones](#placing-stones)).

#### How do I follow a variation?

Where more than one move goes on, the board marks them **A**, **B**, …; **→** follows the main
line (A), **↓** and **↑** switch to the other variations of the move you are on. Picking a
move in *Variations:* beside the board, with a click or with the keys, shows it.

#### Can I try a move of my own?

Yes: click an empty point, or press **Space**, move the cursor with the arrows and press
**Enter**. The stone goes on as a variation, the rules checked. Nothing is saved
([Placing stones](#placing-stones)).

#### Which files does it read?

SGF files (`.sgf`) with one game or many, on any board from 1×1 to 52×52, in UTF-8 or the
charset the file names. See [Files it reads](#files-it-reads).

#### How big a collection can it open?

Any size: the list is read as the file streams by, one game at a time, and fills while you look
(*reading, … %* above it). The memory it takes grows with the list, not with the file; the first
100,000 games are listed, and only the rows in view are drawn, so scrolling stays smooth. Opening a game reads only that game, from where it starts.

#### Can I look at the games in a 7z of thousands of SGF files?

Yes: **Enter** on the archive opens it like a folder, and each `.sgf` file in it shows on the
board as on disk, unpacked into memory when it is looked at, with no copy on the disk (a file
over 64 MB, or a locked one, from a copy in the cache folder): in the desktop app's preview
pane, and in the terminal app with **F3** or **Alt+K**. That works inside another archive too
(a zip of 7z files), and for a 7z split into parts (`games.7z.001`, `.002` …), opened from its
first part. In an archive of 400,000 games, a game shows in under half a second
([Archives as folders](../files/archives.md#limits)).

#### Why are the names in a Chinese, Japanese or Korean file garbled?

The file is in another charset than it says: Coxswain reads UTF-8 first, then the charset the
`CA` property names, then Windows-1252. A file without `CA` in GB2312 or Shift_JIS comes out
as Latin letters; add `CA[GB2312]` (or the right one) to its first node. A name in UTF-8 with
one broken character (some servers cut names in the middle of a character) stays readable: the
broken character shows as �, the rest as written.

#### Can I play a game against a program?

Not yet: you can place stones for both sides, but no program answers.

---
[← Previous: Chess: position index and opening tree](chess-positions.md) · [Next: Draughts games →](draughts.md)
