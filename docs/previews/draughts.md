[← README](../../README.md) · [Docs index](../README.md) · [The preview pane](README.md)

# Draughts games

A **PDN** file (Portable Draughts Notation) holds draughts games: who played, the event, the
result, and every move, often with variations and comments. Coxswain shows its games in the
same **table of games** as [chess games](chess.md), and each game on a **draughts board** with
its squares numbered, stepped through move by move: the pieces a capture takes go, and a man
that reaches the far row becomes a king. You can also [play your own moves](#playing-a-move) on
it. Both apps have it.

![English draughts in the desktop app's window (Alt+K): an 8×8 board in the Nord theme's colours, white and black men as discs, the empty dark squares numbered, the last move's squares tinted, the two men that can take next ringed in the theme's accent, beside it the players, event, English draughts (checkers), 8×8, Black to move and the moves with a comment, the move 17x10 highlighted, and the buttons Games, Previous game, Next game, Flip, Play a move (m) and Save as new PGN](../screenshots/gui-draughts.png)

![The terminal app's draughts view in Classic blue: an English draughts game on an 8×8 board of coloured squares, men drawn from block characters as discs, square numbers on the empty dark squares, the squares of the men that can move tinted magenta, the move 18x9 highlighted among the moves beside it, English draughts (checkers), 8×8 above them, the buttons [f] Flip, [m] Play a move and [s] Save as new PGN under them, and the key line below](../screenshots/tui-draughts.png)

- [Using it](#using-it)
- [The table of games](#the-table-of-games)
- [A game on the board](#a-game-on-the-board)
- [Playing a move](#playing-a-move)
- [Which draughts](#which-draughts)
- [Finding games](#finding-games)
- [Files it reads](#files-it-reads)
- [Settings and config.toml](#settings-and-configtoml)
- [Questions](#questions)

## Using it

**Desktop app.** Put the cursor on a `.pdn` file and the preview pane (**Space**) shows its
table of games. **Enter**, a double-click, **⤢** at the top right, **Alt+K** or *Open games* in the action menu
(**Shift+F10**) and the command list (**F9**) open it in a window of its own; **Esc** closes
that window.

**Terminal app.** **Enter**, **F3** or **Alt+K** on the file opens it full screen; so does *Open games* in
the action menu (**Shift+F10**) and **F9**. **Esc** closes it.

It is the same action as for chess and [Go games](go.md): while the cursor is on it the command line (the status bar in the desktop app) says *Enter: Open games*, and the first few times the cursor rests
on a PDN file, the status line says *Alt+K opens its games: a table, then a board with every
move*. **F1** → *Features* → *Draughts games* has the questions below; **F1** while a games file is open lists its keys and buttons
under *This preview*.

## The table of games

The table is the chess one, without the opening columns:

| Column | What it shows |
|---|---|
| **#** | The game's place in the file |
| **White**, **Black** and their **Elo** | The players, from the `White` and `Black` tags, and `WhiteElo`, `BlackElo` when the file has them |
| **Result** | As the file writes it: `2-0`, `0-2`, `1-1` in international draughts, `1-0`, `0-1`, `1/2-1/2` in others |
| **Date**, **Event** | From the `Date` and `Event` tags |
| **Moves** | How many full moves the main line has |

It fills while the file is read, a file of a million games too, as for chess.

**Filtering.** The same in both apps, as for chess ([The table of games](chess.md#the-table-of-games)):
**/** filters by player; the buttons above the table ask for *Opening or ECO* (**o**), *Years*
(**y**, `1990-2000`) and *Rating at least* (**e**), and *Clear filters* (**c**) clears them all.
The choice beside the buttons filters by result: *Any result*, *2-0 · 1-0*, *0-2 · 0-1* or
*1-1 · ½-½*, each the way international draughts writes it and the way other draughts do;
*Result* (**r**) goes to the next one.

**Sorting.** Desktop: a click on a heading sorts by it, a second click reverses. Both apps: **S**
on the table sorts by the next column, again the other way.

**Opening a game.** **Enter** on its row (desktop app: a double-click too); in the window
(**Alt+K**) the table has the keys at once, in the preview pane click it first (**Esc** there
gives the keys back to the panels).

## A game on the board

The board shows the position after the move you are on, White at the bottom. Men are discs,
white and black; a king is two discs stacked, as on a real board. The terminal app draws them
from block characters when the window has room ([Game pieces in the terminal](game-pieces.md)),
and on a small board as ● (a man) and ♚ (a king). The empty dark squares carry their numbers, as PDN counts them: 1 at
the top left, row by row. The squares the last move went from and to are tinted yellow.

Beside the board, as for chess ([A game on the board](chess.md#a-game-on-the-board)): the heading
with the players and the result, the event, place and date, which draughts it is (*International
draughts, 10×10*, *English draughts (checkers), 8×8*) and whose move it is; the tags; the moves,
a step a move; the move tree with every variation and comment, each move a link; *Variations*
where a move has others played instead of it; the comment; the buttons. The line under the view
says *Game 2 of 7*.

The view's parts take the keys of [Previews in blocks](blocks.md#keys), the same in both apps;
**Tab** goes from part to part (the board has the focus when a game opens):

| Part or button | Keys | What it does |
|---|---|---|
| The board | **→** / **←**, **↓** / **↑**, **Home** / **End** | The next / previous move, the next / previous variation of the move shown, the start / the last move of the line |
| The moves | **→** / **←**, **PgDn** / **PgUp**, **Home** / **End** | The next / previous move, a page of them, the start / the last move of the line (desktop app: **⏮ ◀ ▶ ⏭** too) |
| The move tree | **Enter** on a line chooses its first move (underlined), **← →** another, **Enter** again (desktop app: a click on a move) | Goes to that move |
| *Variations* | **←** **→** | Goes on with the move chosen |
| *Flip* | **f** | Turns the board round, for the next game too (Page Down) until pressed again |
| *Previous game*, *Next game* | **PgUp**, **PgDn** (while the board or the buttons have the focus) | The previous / next game of the table |
| *Save as new PGN* | **s** | The game up to the move shown as PDN, `games line.pdn`, proposed as a new file next to it and shown before it is written ([Save as new PGN](chess-play.md#save-as-new-pgn)) |
| *Games* | **Esc** | Back to the table |
| **Esc** | | On a game: back to the table, as *Games*; on the table: closes the view (desktop app: in the preview pane, the keys back to the panels) |

Each button is in the action menu (**Shift+F10**), the command list (**F9**) and F1's *This
preview* too.

**Captures.** A capture written in full (`28x19x10`) or only from and to (`28x10`) is played
square by square: Coxswain finds the jumps that lead there, by the rules of the game, and takes
off every piece jumped. Where two ways lead to the same square, the one taking the most pieces
is played. A man that ends its move on the far row becomes a king; in English draughts a man
that gets there in a capture stops there.

A move that cannot be played (a square without a piece of the side to move, a step a man or
king may not make, such as a man moving backwards or two squares, a capture the rules do not
allow) stops the positions of its line: the moves after it are still listed, and the heading says
*… could not be played*.

## Playing a move

From any position you can play your own moves, as on a [chess board](chess-play.md#playing-a-move): a move you play goes into the game's move tree as a variation, in this view only; the file is never changed. Only legal moves are played, with the compulsory capture and the rules of the draughts the game is (international, English or Brazilian; others are only shown: a click on the board or *Play a move* there says *this variant is not played*).

| | Both apps | Desktop app, with the mouse |
|---|---|---|
| Play a move | *Play a move* (**m**) asks *Move (PDN: 32-28, 28x19)*: a move `32-28`, a capture `28x19` or in full `28x19x10`; **Enter** plays it. *no move fits* when it is no legal move here, or a capture two paths fit | A click on a piece of the side to move (those that may move are marked): its targets are marked; a click on one plays it |
| A capture has several paths | *Move* asks which: each path as its squares (`30x21x14`); **↑** **↓** and **Enter** | A click on the path |
| Put a piece down again | – | A click on it again, or on a square it cannot reach; **Esc** on the question |

At whichever step is shown, the side to move's pieces that have a legal move are marked in both apps: ringed in the theme's accent colour in the desktop app; in the terminal app their squares are tinted magenta, with a ▸ in the corner where it has room. When a capture is compulsory, only the pieces that can take are marked.

In the terminal app the arrows step through the game, so a move is typed with **m**. *Clear* (**c**) drops your moves, and *Save as new PGN* (**s**) saves the line as PDN.

## Which draughts

| Draughts | Board | Who starts | Rules its moves are read by |
|---|---|---|---|
| International (`GameType "20"`, PDN's default) | 10×10, squares 1–50 | White | Men capture forwards and backwards; kings move and capture any distance along a diagonal |
| English draughts, checkers (`GameType "21"`) | 8×8, squares 1–32 | Black | Men move and capture forwards only; kings one square at a time |
| Pool, Russian, Brazilian (`23`, `25`, `26`) | 8×8 | White (Pool: Black) | As international |
| Canadian (`27`) | 12×12 | White | As international |
| Spanish, Portuguese, Czech (`24`, `28`, `29`) | 8×8 | White | Men move and capture forwards only; kings move and capture any distance along a diagonal |
| Others (Italian, …) | 8×8, or the size their tag gives | White | As English draughts (men forwards only, kings one square) |

The `GameType` tag may give more: `20,W,10,10,N2,0` names who starts (`W` or `B`) and the
board's width and height, even, from 4 to 12. A capture the rules of a variant other than
international, English and Brazilian draughts do not find takes the pieces of the other side between the
squares written. A file without the tag is read by its `FEN` tag when it has one (English
draughts when it names no square past 32); else as English draughts when its first move starts
on a square up to 20 (Black's men in English draughts), else as international draughts.

A game may start from a position of its own: `[FEN "W:W31,32,K46:B1-5,K10"]` (who moves, then
each side's squares, a king's with `K`, runs as `1-5`). Squares written as letters and numbers
(`c3-d4`, row 1 at the bottom), as some 8×8 files have them, are read too.

## Finding games

The search store reads a PDN file as a line per game: the players, event, place, date and
result. So **Find** (**Ctrl+F**) finds a game by a player's name or a tournament. A hit opens
that game: in the desktop app on the board in the preview pane, in the terminal app full
screen. The moves and comments are not in the store.

A store made before this release reads every `.pdn` file again once, for this: only `.pdn`
files, nothing else is read again. As for PGN files, the store keeps up to 4 MB of lines of a
file however large it is.

## Files it reads

| Ending | What |
|---|---|
| `.pdn` | Draughts games in PDN: tags in brackets, moves with numbers, comments in `{}` and after `;`, variations in `()`, `!` `?` and `$1` … annotations, results `2-0` `0-2` `1-1` `0-0` `1-0` `0-1` `1/2-1/2` `*`. Text in UTF-8, else Windows-1252 |

What cannot be read is skipped; nothing in a file can stop the app, and no nesting of
variations, however deep, can run it out of stack: variations deeper than 64 are skipped, a game
is read up to 50,000 moves with its variations, one capture is looked for in at most 20,000
steps and all the captures of a game together in at most 2,000,000; past that a capture is not
played, and its line stops.

## Settings and config.toml

*Settings → Games → Board → Chess board* sets the squares' colours in both apps: from the theme
(`theme`, the default) or a tournament board (`green`, `brown`), as for chess.

| Setting | `config.toml` | Values |
|---|---|---|
| *Chess board* | `[chess] board` | `theme` (default), `green`, `brown` |

## Questions

#### Which kinds of draughts does it read?

International draughts (10×10) and English draughts or checkers (8×8), by the file's
`GameType` tag, else by the first move; Pool, Russian, Brazilian, Canadian, Spanish,
Portuguese and Czech draughts by their tag too. Other `GameType`s are shown on the board size their tag gives. See
[Which draughts](#which-draughts).

#### How is a capture of several pieces shown?

A capture written `28x19x10`, or only `28x10`, is played square by square and every piece it
takes goes; a man that ends on the far row becomes a king. **→** on the moves goes to the position after the
whole capture.

#### Why does a game stop showing positions halfway?

A move could not be played: the heading names it (*14… 19x28 could not be played*), and its
moves are still listed. Often the file's `GameType` is missing and the game is read as the wrong draughts;
add `[GameType "21"]` for English draughts, or `[GameType "20"]` for international.

#### Why are White's pieces at the bottom in a checkers game?

PDN numbers the squares from Black's side: 1 is at the top left, so Black's men start on the
top rows and White's at the bottom, in every kind. *Flip* (**f**) turns the board round.

#### Can I play a game against a program?

Not yet: you can play your own moves on the board, but no draughts engine answers.

---
[← Previous: Go games](go.md) · [Next: Xiangqi games →](xiangqi.md)
