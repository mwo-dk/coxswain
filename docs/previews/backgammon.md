[← README](../../README.md) · [Docs index](../README.md) · [The preview pane](README.md)

# Backgammon matches

A **match file** holds a backgammon match as a program recorded it: the players, the match
length, and each game roll by roll, with the checkers moved, the doubles, takes and drops, and
how the game ended. Coxswain reads GNU Backgammon's match text (`.mat`, which Jellyfish and
other programs write too) and GNU Backgammon's SGF (an `.sgf` file of backgammon games). It
shows a file's games in a **table**, and each game on a **board** stepped through **action by
action**: the 24 points, the bar, the checkers borne off, the dice of the roll shown and the
cube. Both apps have it. Coxswain only reads: it does not play, roll or analyse.

![A backgammon match in the desktop app's window (Alt+K): the board with its triangles, white and black checkers, a black checker on the bar, the point just moved to marked, the dice 2 and 1 beside the bar and the cube at 2 on it; beside it the players and score, the event, the roll shown, who holds the cube, pip counts and the actions listed](../screenshots/gui-backgammon.png)

![The terminal app's backgammon view in Classic blue: the board in stripes with ● checkers in two colours, the point numbers above and below, the dice and the cube in the middle row, the heading with the cube and pip counts, and the actions listed beside it](../screenshots/tui-backgammon.png)

- [Using it](#using-it)
- [The table of games](#the-table-of-games)
- [A game on the board](#a-game-on-the-board)
- [Finding games](#finding-games)
- [Files it reads](#files-it-reads)
- [Questions](#questions)

## Using it

**Desktop app.** Put the cursor on a `.mat` file, or an `.sgf` file of backgammon games, and the
preview pane (**Space**) shows its games. **Enter**, a double-click, **⤢** at the top right,
**Alt+K** or *Open games* in the action menu (**Shift+F10**) and the command list (**F9**) open it
in a window of its own; **Esc** closes that window.

**Terminal app.** **Enter**, **F3** or **Alt+K** on the file opens it full screen; so does *Open
games* in the action menu (**Shift+F10**) and **F9**. **Esc** closes it.

It is the same action as for chess and the other games: while the cursor is on a match file the
command line (the status bar in the desktop app) says *Enter: Open games*. **F1** → *Features* →
*Backgammon matches* has the questions below; **F1** while a match is open lists its keys and
buttons under *This preview*.

A file of one game opens on its board at once; a file of several opens on the table.

## The table of games

| Column | What it shows |
|---|---|
| **#** | The game's number in the file |
| **White**, **Black** | The players: a `.mat` file's left and right columns, an SGF file's `PW` and `PB` |
| **Score** | The score before the game, White's first: `2–0` |
| **Result** | `1-0` when White won, `0-1` when Black won, `*` for a game the file stops in |
| **Points** | What the game was worth: the cube's value, twice for a gammon, three times for a backgammon |
| **Moves** | How many actions the game has: rolls, doubles, takes and drops |

The line under the view says how many games there are and the match length (*3-point match*, or
*Money game*). A file of more than 10,000 games, or longer than 64 MB, or with more than a
million actions in all, adds *the first n games only*. **Enter** on a row opens that game (desktop app: a double-click too).

## A game on the board

The board is drawn from White's side and numbered as White counts: White's home (points 1 to 6)
at the bottom right, Black's home (White's 19 to 24) at the top right, the bar in the middle and
the tray of checkers borne off at the right edge. The point numbers stand above and below the
board. A point shows up to five checkers; with more, it shows four and the count. White's
checkers on the bar wait at the top of the bar, Black's at the bottom; each side's tray is by its
home.

In the middle row: the dice of the roll shown, on the mover's right (White's beside its home,
Black's on the left), and the cube's value on the bar while it is in play. The points a turn
ended on are marked: tinted yellow in the desktop app, highlighted in the terminal app.

The desktop app draws the points as triangles in the board colours of `[chess] board`, with
white and black discs for the checkers; the terminal app draws the points as stripes and every
checker as `●`, White's light and Black's dark.

Beside the board:

- the players and the score before the game (*Anna 2 – 0 Bram*), the event, place and date, the
  match length, the game's number and *Crawford game* when it is one;
- the action shown, as the mover wrote it, and how far along (*Anna 3-1: 8/5 6/5 (1 of 10)*;
  doubles, takes and drops as *Bram: Doubles to 2*, *Anna: Takes*);
- the cube (*Cube: 2, held by Anna*, *in the middle*, or *No cube: the Crawford game*), the pip
  counts, the checkers on the bar and those borne off;
- at the last action, how the game ended (*Winner: Anna · points: 2 (double declined)*), or why
  Coxswain could not read it to its end;
- the actions, one a line, *Before the first move* first;
- the buttons *Games* (**Esc**), *Previous game* (**PgUp**) and *Next game* (**PgDn**), for a
  file of more than one game.

The moves keep the file's own numbering: each player counts the points from their own end, so
Black's *8/4* is White's 17 to 21.

| Keys | What they do |
|---|---|
| **→** / **←** | The next or the previous action |
| **Home** / **End** | Before the first action, the last action |
| **Enter** on an action | Goes to that action |
| **PgDn** / **PgUp** | The next or the previous game |
| **Esc** | Back to the table; in a file of one game, closes the view |
| **Tab** | From part to part: the board, the actions, the buttons |

The parts take the keys of [Previews in blocks](blocks.md#keys), the same in both apps.

## Finding games

The search store reads a match file as a line per game: the players, the event, place and date,
the game's number and its result. So **Find** (**Ctrl+F**) finds a game by a player's name or an
event, and a hit opens that game on its board. A store made before this release reads every
`.mat` file again once, for this: only `.mat` files, nothing else is read again. An `.sgf` file
of backgammon games the store has already read keeps its text until the file changes.

## Files it reads

| Ending | What |
|---|---|
| `.mat` | GNU Backgammon's match text, as GNU Backgammon, Jellyfish and other programs export it: `; [Event "…"]` header lines, `N point match`, then each game with its `Game N` line, the two players and their scores, and numbered lines of the left (White) and right (Black) player's actions: `31: 8/5 6/5`, `Doubles => 2`, `Takes`, `Drops`, `Wins 2 points`. Text in UTF-8, else Windows-1252 |
| `.sgf` | GNU Backgammon's SGF (`GM[6]`): one game per tree, its main line, set-up positions and the cube (`AW`, `AB`, `CV`, `CO`), the match facts in `MI` |

A `.mat` file is shown as a match only when its text is one: MATLAB's binary `.mat` files and
Octave's text ones are shown as before. An `.sgf` file is shown as backgammon when its first game
says `GM[6]`; any other is a [Go game](go.md). Coxswain reads a match file as it streams by, up
to its first 64 MB, 10,000 games and 10,000 actions a game.

Variants (Nackgammon, Hypergammon), beavers and other games are not plain backgammon as the
rules play it: the table's line says so. eXtreme Gammon's `.xg` files are a closed binary format
and are not read.

## Questions

#### Does it analyse the moves?

No. It plays the file's moves by the rules, so the board is always right, but it judges nothing:
no equities, no blunders, no engine. To analyse a match, open it in GNU Backgammon.

#### Which files does it read?

GNU Backgammon's match text (`.mat`, which Jellyfish and other programs write too) and its SGF
(`.sgf` files of backgammon games). XG files (`.xg`) are a closed format and are not read.

#### Why does my MATLAB .mat file not open as a match?

A `.mat` file opens as a match only when its text is one: within its first lines it has
`N point match` or `Game N`. MATLAB's binary `.mat` files and Octave's text ones are shown as
before, as text or bytes.

#### Why are Black's moves numbered differently from the board?

Each player counts the points from their own end, and the files write each move in its mover's
numbering. The board is numbered as White counts, so Black's *13/11* is White's 12 to 14.

#### Does it read a very long match?

Yes. The file is read as it streams by, one game at a time, up to its first 64 MB and 10,000
games: a real match, even a long one, is a few MB, so it is read to its end. A file past either
limit lists the games before it and says *the first n games only* on the line under the table.
Find reads a match's games from its first 16 MB.

#### Why does a game stop before its end?

The file has a move the rules refuse, or a word the format does not have there. The heading at
the last action says where Coxswain stopped (*Read up to action 12*); the moves before it are
shown as written.

---
[← Previous: Bridge deals](bridge.md) · [Next: Neural network models →](neural-networks.md)
