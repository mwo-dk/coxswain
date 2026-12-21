[← README](../../README.md) · [Docs index](../README.md) · [The preview pane](README.md)

# Shogi games

**KIF** and **CSA** files hold shogi games: who played, the event, the handicap, and every
move, KIF files often with variations and comments. Coxswain shows their games in the same
**table of games** as [chess games](chess.md), and each game on a **9×9 shogi board** with the
pieces each side holds in hand, stepped through move by move: a piece taken goes to the hand
of the side that took it, a drop comes out of it, a promoted piece turns over. You can also
[play your own moves](#playing-a-move) on it, drops and promotions included. Both apps have
it.

![A shogi game in the desktop app's window (Alt+K) at step 13, Sente to move: the 9×9 board on the Nord theme's colours, the pieces as five-sided tiles with their kanji, Gote's turned round, the square of Gote's dropped pawn tinted, Sente's pieces that can move and its pawn in hand ringed in the theme's accent, Gote's hand empty above the board and Sente's pawn in hand below it, beside it the players Ada Vance – Kenji Mori, the list of steps at step 13, the moves in Japanese with a comment and a variation, and the buttons Flip (f) and Play a move (m)](../screenshots/gui-shogi.png)

![The terminal app's shogi view in Classic blue: the board's squares in two shades of the theme's colour, each piece a light five-sided tile drawn from block characters with its kanji on it, Gote's tiles pointing down, the last move's squares tinted, the squares of the pieces Sente can move tinted magenta, the files 9 to 1 above and the ranks 一 to 九 beside, the moves beside it, and the buttons [f] Flip and [m] Play a move under them](../screenshots/tui-shogi.png)

- [Using it](#using-it)
- [The table of games](#the-table-of-games)
- [A game on the board](#a-game-on-the-board)
- [Playing a move](#playing-a-move)
- [Variations and comments](#variations-and-comments)
- [Finding games](#finding-games)
- [Files it reads](#files-it-reads)
- [Questions](#questions)

## Using it

**Desktop app.** Put the cursor on a `.kif`, `.kifu` or `.csa` file and the preview pane
(**Space**) shows its table of games. **Enter**, a double-click, **⤢** at the top right, **Alt+K** or *Open games* in the
action menu (**Shift+F10**) and the command list (**F9**) open it in a window of its own;
**Esc** closes that window.

**Terminal app.** **Enter**, **F3** or **Alt+K** on the file opens it full screen; so does *Open games* in
the action menu (**Shift+F10**) and **F9**. **Esc** closes it.

It is the same action as for chess, [Go](go.md), [draughts](draughts.md) and
[xiangqi](xiangqi.md): while the cursor is on it the command line (the status bar in the desktop app) says *Enter: Open games*, and the first few times the cursor rests on a shogi file, the status line
says *Alt+K opens its games: a table, then a board with every move*. **F1** → *Features* →
*Shogi games* has the questions below; **F1** while a games file is open lists its keys and
buttons under *This preview*.

## The table of games

The table is the chess one, without the opening columns. A KIF file is one game; a CSA file
can hold many, one after another.

| Column | What it shows |
|---|---|
| **#** | The game's place in the file |
| **Sente**, **Gote** | The players: KIF's `先手` and `後手` (`下手` and `上手` in a handicap game), CSA's `N+` and `N-` |
| **Result** | `1-0` when Sente won, `0-1` when Gote did, `1/2-1/2` for a repetition or impasse, `*` when the game stops unfinished |
| **Date**, **Event** | KIF's `開始日時` and `棋戦`, CSA's `$START_TIME` and `$EVENT` |
| **Moves** | How many moves the main line has, each side's counted |

**Filtering and sorting** are as for chess, the same in both apps: **/** filters by player, the
buttons above the table ask for *Years* (**y**) and *Rating at least* (**e**) and *Clear
filters* (**c**) clears them; a click on a heading (desktop app) or **S** sorts. The choice beside
the buttons filters by result: *Any result*, 1-0, 0-1 or ½-½; *Result* (**r**) goes
to the next one.

**Opening a game.** **Enter** on its row (desktop app: a double-click too); in the window
(**Alt+K**) the table has the keys at once, in the preview pane click it first (**Esc** there
gives the keys back to the panels).

## A game on the board

Sente is at the bottom. Each piece is its kanji: 歩 香 桂 銀 金 角 飛 and the kings 玉 (Sente's)
and 王 (Gote's); promoted, と 杏 圭 全 馬 龍. In the desktop app a piece is a five-sided tile, Gote's
turned round, a promoted one written in red. The terminal app draws the same where the window
has room for squares of three rows (about 36 rows and 100 columns): each piece a light tile
drawn from block characters with its kanji on it as text, Gote's pointing down, a promoted one's
kanji in red, on squares in two shades of the board's colour; where the terminal shows pictures,
the desktop app's tiles themselves ([Game pieces in the terminal](game-pieces.md)). On a
smaller window Gote's pieces have a `v` before them and are red, as KIF's board diagrams write
them, and an empty square is `・`. The files are numbered ９ to １ above the board, the ranks 一
to 九 beside it. The squares the last move went from and to are tinted yellow.

Above the board, the pieces in hand of the side at the top (Gote, or Sente when the board is
flipped); below it, those of the side at the bottom: each piece with its count, `–` for none,
the row named *Gote in hand* or *Sente in hand*. They turn round with the board.

Beside the board, as for chess ([A game on the board](chess.md#a-game-on-the-board)): the heading
with the players and the result, the event, place and date, and *Sente (▲) to move* or *Gote (△)
to move*; the tags; the moves, a step a move, in Japanese, each with ▲ for Sente or △ for Gote:
`▲７六歩`, `△同　銀` (onto the square of the move before), `▲４五角打` (a drop), `▲２二角成` (a
promotion), CSA moves written the same way; the move tree with every variation and comment,
each move a link; *Variations* where a move has others played instead of it; the comment; the
buttons. The line under the view says *Game 1 of 2*.

The view's parts take the keys of [Previews in blocks](blocks.md#keys), the same in both apps;
**Tab** goes from part to part (the board has the focus when a game opens):

| Part or button | Keys | What it does |
|---|---|---|
| The board | **→** / **←**, **↓** / **↑**, **Home** / **End** | The next / previous move, the next / previous variation of the move shown, the start / the last move of the line |
| The moves | **→** / **←**, **PgDn** / **PgUp**, **Home** / **End** | The next / previous move, a page of them, the start / the last move of the line (desktop app: **⏮ ◀ ▶ ⏭** too) |
| The move tree | **Enter** on a line chooses its first move (underlined), **← →** another, **Enter** again (desktop app: a click on a move) | Goes to that move |
| *Variations* | **←** **→** | Goes on with the move chosen |
| *Flip* | **f** | Turns the board round: Gote at the bottom, for the next game too (Page Down) until pressed again |
| *Previous game*, *Next game* | **PgUp**, **PgDn** (while the board or the buttons have the focus) | The previous / next game of the table |
| *Games* | **Esc** | Back to the table |
| **Esc** | | On a game: back to the table, as *Games*; on the table: closes the view (desktop app: in the preview pane, the keys back to the panels) |

Each button is in the action menu (**Shift+F10**), the command list (**F9**) and F1's *This
preview* too. A shogi game has no *Save as new PGN*: its files are not PGN.

A move of the file that cannot be played (no piece of the side to move where it starts, its own
piece where it goes, a drop of a piece not in hand) stops the positions of its line, and the
heading says *… could not be played*. The file's moves are not checked further; the moves you
play are ([Playing a move](#playing-a-move)).

**Handicaps and set positions.** KIF's `手合割` takes the handicap's pieces off Gote's side
(`香落ち`, `角落ち`, `飛車落ち`, `飛香落ち`, `二枚落ち`, `四枚落ち`, `六枚落ち`, `八枚落ち`,
`十枚落ち`), and Gote moves first. A KIF board diagram (the `|v香v桂 ・…|` lines with
`先手の持駒` and `後手の持駒`), or CSA's `P1` … `P9`, `P+`, `P-` and `PI` lines, sets the
position the game starts from.

## Playing a move

From any position you can play your own moves, as on a [chess board](chess-play.md#playing-a-move): a move you play goes into the game's move tree as a variation, in this view only; the file is never changed. Only legal moves are played: a piece moves as its kind does, a king is not left in check, a pawn is not dropped on a file with another of yours.

| | Both apps | Desktop app, with the mouse |
|---|---|---|
| Play a move | *Play a move* (**m**) asks *Move (USI: 7g7f, B\*5e)*: a move `7g7f`, a drop `B*5e`, a promotion `8h2b+`; **Enter** plays it. *no move fits* when it is no legal move here | A click on a piece of the side to move: it is marked and the squares it can reach are marked; a click on one plays it |
| Drop a piece | Type it as above | A click on a piece in hand (the side to move's pieces that can be dropped are marked), then on a marked square |
| A piece may promote | *Promote to* asks: the promoted piece first, then the piece as it is; **↑** **↓** and **Enter** | A click on the piece |
| Put a piece down again | – | A click on it again, or on a square it cannot reach; **Esc** on the promotion question |

At whichever step is shown, the side to move's pieces that have a legal move, and the pieces in its hand it can drop, are marked in both apps: ringed in the theme's accent colour in the desktop app; in the terminal app their squares are tinted magenta, with a ▸ in the square's corner where it has room. Both hands show from the start, `–` while empty, so the board stays where it is when the first piece is taken.

In the terminal app the arrows step through the game, so a move is typed with **m**; a click with the mouse works as in the desktop app where the terminal sends mouse clicks. *Clear* (**c**) drops your moves.

## Variations and comments

A KIF file's `変化：12手` starts a variation at move 12: it goes on from the position before
that move, in the line read last that reached it. Variations show in brackets in the move tree, as
for chess; *Variations* chooses between a move and the ones played instead of it. A comment (`*`
lines in KIF, `'` lines in CSA) shows after its move in the move tree, and under the moves while
that move is shown.

## Finding games

The search store reads a shogi file as a line per game: the players, event, place, date and
result. So **Find** (**Ctrl+F**) finds a game by a player's name or a tournament, and a hit
opens that game. A store made before this release reads every `.kif`, `.kifu` and `.csa` file
again once, for this: only those files, nothing else is read again.

## Files it reads

| Ending | What |
|---|---|
| `.kif`, `.kifu` | KIF, as Kifu for Windows and most shogi programs write it: the header, the moves with the squares they come from, `同`, `打`, `成` and `不成`, comments, variations, handicaps, board diagrams. Text in UTF-8, else Shift_JIS (a `.kif` file's usual) |
| `.csa` | CSA: one game or many, cut at a line of `/`; players, event, start time, the position (`PI`, `P1` … `P9`, `P+`, `P-`), moves such as `+7776FU`, the end (`%TORYO`, `%SENNICHITE` …), comments. Several statements on a line, split by commas |

Files are read as they stream by, a game at a time. What cannot be read is skipped; nothing in
a file can stop the app or run it out of stack: a game is read up to 16 MB and 50,000 moves with
its variations, at most 10,000 variations, and the first 100,000 games of a CSA file.

## Questions

#### Which files does it read?

KIF (`.kif` in Shift_JIS, `.kifu` in UTF-8) with their variations and comments, and CSA
(`.csa`), one game or many; handicaps and board diagrams start a game of their own. See
[Files it reads](#files-it-reads).

#### Why are Gote's pieces marked v?

Gote's pieces point the other way: the desktop app turns them round, and so does the terminal
app when the window has room for tiles (Gote's point down). On a smaller window the terminal
app writes them with a `v` before them and in red, as KIF's board diagrams do.

#### Why does a game stop showing positions halfway?

A move could not be played: the heading names it. Often the KIF file has no
square the piece came from (`７六歩` without `(77)`) and two pieces of that kind could go
there; Coxswain then takes it for a drop.

#### Can I play a game against a program?

Not yet: you can play your own moves on the board, but no shogi engine answers.

---
[← Previous: Xiangqi games](xiangqi.md) · [Next: Bridge deals →](bridge.md)
