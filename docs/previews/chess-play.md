[← README](../../README.md) · [Docs index](../README.md) · [The preview pane](README.md)

# Chess: playing on and the engine

On any position of a [chess game](chess.md), an EPD or FEN position, or a Polyglot book's board,
you can **play your own moves**: what would have happened after 15…Qxd7, or a line you want to
try. A move you play goes into the game's **move tree** as a variation, in this view only; the
file is never changed. **Save as new PGN** proposes the game up to the move shown as a new file
next to it. An installed **chess engine** (Stockfish, or any UCI engine) can show its **best lines
and evaluation** for the position on the board, and **analyse a whole game**: an evaluation bar
beside the board, a graph of the game, and the moves that lose marked `?!`, `?` or `??`, saved as
an annotated PGN file when you ask. Both apps have it, in the same view
([Previews in blocks](blocks.md)).

![The Opera Game in the desktop app at 15…Nxd7: Engine on, Stockfish 17.1 at depth 20 above the moves with 1–3 step through a line and its three lines numbered 1 to 3; line 1 (mate in two: Qb8+ Nxb8 Rd8#) stepped through to its second move, Nxb8, which is marked and shown on the board, with Line 1, move 2 of 3 under the lines and the buttons Play this line and Back to the game](../screenshots/gui-chess-play.png)

<!-- screenshot: gui-chess-play.png: the Opera Game in the desktop app's games window in blocks at 15…Nxd7, Engine on: the table headed Stockfish 17.1 · depth 20 with its three lines, line 1 (Qb8+ Nxb8 Rd8#) stepped through to Nxb8 on the board, the line under the view Line 1, move 2 of 3, the buttons Line 1 to Line 3, Play this line and Back to the game -->

![The terminal app in the Opera Game at 15…Nxd7, its pieces drawn in block characters; above the moves Stockfish 17.1 at depth 20 with 1–3 step through a line, its three lines numbered 1 to 3, line 1 (mate in two: Qb8+ Nxb8 Rd8#) stepped through to its second move, Nxb8, marked and shown on the board, and Line 1, move 2 of 3 under the lines with the keys](../screenshots/tui-chess-play.png)

<!-- screenshot: tui-chess-play.png: the terminal app (Classic blue) with the Opera Game full screen in blocks at 15…Nxd7, Engine on: the engine's table with Stockfish 17.1 · depth 20 and three lines, line 1 stepped through to Nxb8 on the board, Line 1, move 2 of 3 on the line under the view, the buttons [1] Line 1 to [3] Line 3, Play this line and Back to the game -->

- [Playing a move](#playing-a-move)
- [Your line](#your-line)
- [Save as new PGN](#save-as-new-pgn)
- [The engine](#the-engine)
- [Choosing an engine](#choosing-an-engine)
- [How long the engine thinks](#how-long-the-engine-thinks)
- [The engine's own options](#the-engines-own-options)
- [Stepping through an engine line](#stepping-through-an-engine-line)
- [Analysing a whole game](#analysing-a-whole-game)
- [Positions remembered](#positions-remembered)
- [Settings and config.toml](#settings-and-configtoml)
- [Questions](#questions)

## Playing a move

Open a game, a position or a book as on [Chess games](chess.md#using-it) (**Alt+K**, **F3** in
the terminal app). Then, from the position on the board, the same in both apps:

| | Both apps | Desktop app, with the mouse |
|---|---|---|
| Play a move | *Play a move* (**m**) asks for it: type it as SAN or UCI (`Nf3`, `e4`, `O-O`, `g1f3`), **Enter** plays it. Type only its beginning (`N`, `Nf`, `e`) and the legal moves it starts are listed beside the board, their squares lit on it: the only one is played at once, of several **↑** **↓** and **Enter** play one (**Esc** drops the list). *no move fits* when none does | A click on a piece of the side to move: it is marked, and the squares it can reach are marked. A click on one of them plays it. *Play a move* works too, in a field at the button, and a click on a move of the list |
| A pawn reaches the last rank | *Promote to* asks which piece: **↑** **↓** and **Enter** | A click on the piece |
| Put a piece down again | – | A click on it again, or on a square it cannot reach; **Esc** on the promotion question |

Only legal moves can be played: castling, en passant and promotion as the rules have them.
Moves are played on [draughts](draughts.md#playing-a-move), [xiangqi](xiangqi.md#playing-a-move) and [shogi](shogi.md#playing-a-move) boards too, by their own rules and notations; the engine is for chess only.

When the move you play is the one the game goes on with, or one of its variations, Coxswain
just steps there. Any other move is added to the game's move tree as a new variation, and the
board goes on from it.

## Your line

A move you play joins the move tree where you played it, as a variation in brackets after the
move it replaces; moves you play after it go on with it. The moves part follows it: it shows
the line from the start through your moves, and **←** **→** step through it as through the
game. *Variations*, at the position you played from, lists the game's move and yours, to go
back and forth between them.

Your moves are kept while the game is open: *Clear* (**c**, shown once you played a move)
drops them and goes back to the last of the game's own moves on the way; opening another game,
going back to the table or closing the view drops them too. *Save as new PGN* (**s**) keeps the
line you are on.

In a Polyglot book a move you play is played on the book's board, as a move of the book's table
is, and **←** on the moves takes it back.

## Save as new PGN

*Save as new PGN* (**s**, in **Shift+F10** and **F9** too) makes a new PGN file of the game
up to the move shown, through the variation it is in: the game's tags, and the moves from the
start to the move on the board, without the other variations. A game that starts from a set-up
position (an EPD position too) gets its `SetUp` and `FEN` tags, so the line opens from the same
position. At the start, with nothing to save, it says *Nothing played yet*; it is not there for
shogi games. A draughts game is saved as PDN, `games line.pdn`; a xiangqi game with your line
of tree moves ([Xiangqi](xiangqi.md)) keeps the game up to the move shown and then your line.

The file is proposed as a new file beside the games file, as every preview's change is
([Proposed changes](proposed-edits.md)): Compare shows it, marked *(new file)*, with the
question *Save this change?*; **F2** or **Ctrl+S** (desktop app: the **Save** button too)
writes it, **Esc** (**Discard**) writes nothing, and **Ctrl+Z** takes a saved one back. Its
name is the game file's with ` line` added, `games line.pgn`, then `games line (2).pgn` and on
(`.pgn`, `.pgn.gz`, `.si4`, `.cbh`,
`.epd`, `.bin`, `.pdn`, `.kif`, `.csa`, `.pbn` and the other games endings are cut from the
name); no file is ever written over, and the game file itself stays as it is. The new file is a
normal PGN file: **Enter** or **Alt+K** on it shows it in the table, and any chess program
reads it.

### A game from inside an archive

For a game read from inside an archive, Save asks where the new file goes: beside the archive
(the default, **b** or **Enter** in the terminal app), in another folder you type (**f**), or
inside the archive (**i**), which is offered only for an archive Coxswain can write (a zip, 7z
or tar; not a disk image, a mailbox, an archive split into parts, or one inside another). The
desktop app asks the same with a choice under the difference. The names are the same, and no
file is ever written over.

## The engine

*Engine* among the buttons (**a**, both apps) asks the installed chess engine about the position
on the board, again each time it changes. Beside the board, under the game's parts, a table
shows the engine and how deep it looked in its heading, *Stockfish 17.1 · depth 22*, then its
best lines, the best first, each with its evaluation from White's side and its moves:

| Stockfish 17.1 · depth 22 | Move |
|---|---|
| +0.35 | ♘f3 d5 g3 ♘f6 ♗g2 |
| +0.28 | d4 ♘f6 c4 e6 |
| +0.20 | e4 c5 ♘f3 |

`+0.35` is about a third of a pawn better for White, `−1.20` a pawn and more for Black, `#3` White
mates in three, `#−2` Black mates in two. The evaluation also shows in the heading (*White to
move · +0.35*) and on the bar beside the board. While it thinks, *The engine is thinking…* stands
there. *Best move* (**b**) plays the engine's best move. *Line 1* to *Line 5* (**1** to **5**, as
many as it shows) step through a line without playing it ([below](#stepping-through-an-engine-line)).
*Engine* (**a**) again stops asking. With *Chess engine on* (`[chess] analysis`) the engine is on
from the start of every view.

**What it needs.** An engine installed on this computer: Coxswain never downloads one and nothing
is sent anywhere. It talks UCI to the engine over its standard input and output and starts it
anew for each position, for *Engine time* (1 second unless set; [How long the engine
thinks](#how-long-the-engine-thinks)). With no engine found the line says how to install
Stockfish here:

| System | Install Stockfish |
|---|---|
| FreeBSD | `pkg install stockfish` |
| NetBSD | `pkgin install stockfish` |
| OpenBSD | `pkg_add stockfish` |
| Linux | `sudo apt install stockfish`, `sudo dnf install stockfish`, `sudo zypper install stockfish`; on Arch Linux it is only in the AUR |
| macOS | `brew install stockfish` |
| Windows | `winget install --id Stockfish.Stockfish -e`, or download it from stockfishchess.org into a folder on your PATH (its long name, `stockfish-windows-x86-64-avx2.exe`, is found as it is), or name its path in *Settings → Games → Chess engine* |

**Without an installed engine.** When no Stockfish is installed and podman or docker is,
Coxswain runs Stockfish from its own container image, `ghcr.io/mwo-dk/coxswain-stockfish`
(about 70 MB): pull it once in the desktop app's *Settings → Previews → Preview tools*, the *Chess engine (Stockfish)* row (the
terminal app uses it once pulled, or after `podman pull ghcr.io/mwo-dk/coxswain-stockfish:latest`).
It then runs without network, with a read-only root, no capabilities, bounded memory and no
folder of yours ([What a container may do](containers.md#what-a-container-may-do)). Until it is
pulled, the line under the view says so. *Settings → Previews → Preview
tools → Chess engine (Stockfish)* (`[preview.tools] chess_engine = "container"`) uses the image even
with Stockfish installed, *Installed* (`"local"`) never, *Off* (`"off"`) neither.

Any other UCI engine works too ([Choosing an engine](#choosing-an-engine)). With *Chess engine on*
set and no engine found, a notice says so once, with the line that installs Stockfish.

## Choosing an engine

![Settings → Games in the desktop app at Chess engines: Stockfish chosen, found at /home/demo/engines/stockfish; Leela Chess Zero, Berserk, Ethereal, RubiChess, Koivisto, Igel, Arasan, Fruit and Fairy-Stockfish not installed, each with its site, Leela's note about its network file, Fruit's and Fairy-Stockfish's notes](../screenshots/gui-chess-engines.png)

*Settings → Games → Chess engines* lists the UCI engines Coxswain knows, in both apps. For each
it shows where it is installed, or *not installed* with the line that installs it on this system
(only from official packages) and its official site. Settings only looks whether the program is
there, on your PATH or in `/usr/games` (on Windows also in WinGet's package folders); it never runs an engine until you press **Test engine**.

- Desktop app: click the round button before an engine to choose it.
- Terminal app: **↑** **↓** to an engine, **Enter** chooses it, **C** copies its install line (or its
  site when it has none).

Choosing Stockfish leaves `[chess] engine` empty, so Coxswain's Stockfish container image is still
used when no Stockfish is installed. Choosing another sets `[chess] engine` to its program's name.
Any engine not on the list: type its program's name or path in *Chess engine* (`~` is your home
folder). `coxswain-gui --settings=chess_engines` (or `coxswain --settings=chess_engines`) opens
Settings here.

| Engine | Program | Install | Note |
|---|---|---|---|
| Stockfish | `stockfish` | FreeBSD `pkg install stockfish`; NetBSD `pkgin install stockfish`; OpenBSD `pkg_add stockfish`; Debian and Ubuntu `sudo apt install stockfish`; Fedora `sudo dnf install stockfish`; openSUSE `sudo zypper install stockfish`; macOS `brew install stockfish`; Windows `winget install --id Stockfish.Stockfish -e` | The default |
| Leela Chess Zero | `lc0` | macOS `brew install lc0`; elsewhere from [lczero.org](https://lczero.org/play/download/) | Needs a network (weights) file: download one from lczero.org, then set its path in the engine's `WeightsFile` option ([The engine's own options](#the-engines-own-options)); `Backend` picks the GPU or CPU code |
| Berserk | `berserk` | [Its releases](https://github.com/jhonnold/berserk/releases) | |
| Ethereal | `ethereal-chess` (Debian), `ethereal` | Debian and Ubuntu `sudo apt install ethereal-chess`; elsewhere [from its source](https://github.com/AndyGrant/Ethereal) | |
| RubiChess | `RubiChess` | [Its releases](https://github.com/Matthies/RubiChess/releases) | |
| Koivisto | `Koivisto` | [Its releases](https://github.com/Luecx/Koivisto/releases) | |
| Igel | `igel` | [Its releases](https://github.com/vshcherbyna/igel/releases) | |
| Arasan | `arasanx-64` | [arasanchess.org](https://www.arasanchess.org/) | |
| Fruit | `fruit` | NetBSD `pkgin install fruit`; Fedora `sudo dnf install fruit` | Fruit 2.1 from 2005; it has no official site any more. FreeBSD's and Homebrew's `fruit` are another program |
| Fairy-Stockfish | `fairy-stockfish` | Debian and Ubuntu `sudo apt install fairy-stockfish`; macOS `brew install fairy-stockfish`; elsewhere [its releases](https://github.com/fairy-stockfish/Fairy-Stockfish/releases) | Plays chess variants too (xiangqi, shogi and more); Coxswain asks it about chess |

On Windows a downloaded engine that kept its long name (`stockfish-windows-x86-64-avx2.exe`,
`RubiChess-…-x86-64-avx2.exe`) is found by the start of its name in a folder on your PATH or in
WinGet's package folders. Your Downloads folder is never searched, since whatever lands there would
run as the engine: move the file to a folder on your PATH, or name its path in *Chess engine*.
Elsewhere, a program with another name is found by its path in *Chess engine*. Crafty is not listed: it speaks the xboard protocol, not UCI.
Komodo Dragon is not listed either: its site has closed.

## How long the engine thinks

*Engine stops after* chooses what ends the engine's thinking about a position:

| Choice | `[chess] engine_limit` | Sent to the engine | Set by |
|---|---|---|---|
| *Time* (default) | `"time"` | `go movetime 1000` | *Engine time (ms)*, `engine_time` |
| *Depth* | `"depth"` | `go depth 20` | *Engine depth*, `engine_depth`: 1 to 99 half-moves, default `20` |
| *Positions searched* | `"nodes"` | `go nodes 1000000` | *Engine positions*, `engine_nodes`: 1000 and up, default `1000000` |

A depth or a number of positions gives the same answer on any machine, only sooner or later; a time
gives a deeper answer on a faster one. So that a slow engine or a large number never keeps the view
waiting, an engine that has not answered after 60 seconds (after its time and 5 seconds, by time) is
told to stop and gives its best line so far.

A whole game analysed with *Analyse game* (**g**) has the same three of its own: *Whole-game analysis stops after*
(`review_limit`), *Analysis time a move (ms)* (`review_time`), *Whole-game depth* (`review_depth`,
default `14`) and *Whole-game positions* (`review_nodes`, default `300000`).

## The engine's own options

![Engine options in the desktop app after Test engine: Engine: Stockfish 17.1, Reset to engine defaults and Open config.toml, then its options as fields: Threads 4 and Hash 256 with Default beside them, Skill Level 20, UCI_LimitStrength a tick box, UCI_Elo 1800, SyzygyPath, EvalFile, each with what it takes and its default](../screenshots/gui-chess-engine-options.png)

![The same in the terminal app: Chess engines with (•) Stockfish and ( ) for the others, not installed, [ Test engine ], Engine: Stockfish 17.1, its options with Threads 4, Hash 256, UCI_Elo 1800 chosen and the others at their defaults; below, a whole number from 1320 to 3190 · default 1320 and the keys Enter change · Delete engine default · O config.toml](../screenshots/tui-chess-engines.png)

Every UCI engine names its own options when it starts: Stockfish's `Threads`, `Hash`, `Skill
Level`, `UCI_LimitStrength` and `UCI_Elo`, Leela Chess Zero's `WeightsFile` and `Backend`. **Test
engine** under *Engine options* runs the chosen engine, shows its name (*Engine: Stockfish 17.1*)
and lists its options, each as the control its kind asks for:

| Kind | Desktop app | Terminal app |
|---|---|---|
| A number (`spin`) | A number field, from its least to its most | **Enter**, type the number, **Enter** |
| On or off (`check`) | A tick box | **Enter** switches it |
| One of several (`combo`) | A list | **Enter** takes the next value |
| A text (`string`) | A text field | **Enter**, type it, **Enter** |

Beside each is what it takes and the engine's default. A value you set is written to config.toml
under `[chess.engines."<engine>"]`, by the engine's name without its version (`Stockfish`, `Lc0`),
so each engine keeps its own options when you switch, and an engine upgraded keeps them too. One not
set is not sent: the engine's own default applies. *Default* beside an option (desktop) or
**Delete** on it (terminal) takes it out again, and the engine's table with its last option;
**Reset to engine defaults** takes out all of this engine's. A value the engine does not take is
refused with the reason, and both apps show the stored value (or the engine's default) again; in
the terminal app it is selected, so typing replaces it. In the terminal app **Enter** opens the field with the value (or
the engine's default) selected, so typing replaces it. *Open config.toml* (desktop) or **O** on an option (terminal) opens config.toml at the
engine's table, for options typed there by hand.

```toml
[chess.engines.Stockfish]
Threads = 4
Hash = 256
UCI_Elo = 1800

[chess.engines.Lc0]
WeightsFile = "~/lc0/BT4-1024x15x32h.pb.gz"
Backend = "eigen"
```

**Checked before it is sent.** A value is sent only when the engine lists the option and the value
fits it: a number within the engine's least and most, true or false, one of the listed values, a
text of at most 1024 characters with no line break. Coxswain also keeps `Threads` to this
computer's logical processors and `Hash` (in MB) to half its memory, or 1 GB in Coxswain's Stockfish
container (which may use 3 GB). The values go to the engine as UCI `setoption` lines on its
standard input, never through a shell. An option the engine does not list, or a value that does
not fit, is not sent: Settings lists it under the options with why, and the first analysis of the
session says *Options for Stockfish not sent: …* on the line under the view.

**Strength.** Setting `UCI_Elo` also turns `UCI_LimitStrength` on, unless you set that yourself.
Stockfish also has `Skill Level`, 0 to 20. Engines that offer neither play at full strength.

Coxswain sets `MultiPV` (from *Engine lines*), `UCI_Chess960` (for Chess960 positions) and `Ponder`
itself, so they are not shown; nor are an engine's buttons (such as `Clear Hash`), since each
analysis starts the engine afresh. The container Stockfish takes the same options.

## Stepping through an engine line

Each of the engine's lines is a row of its table, and has a button of its own, *Line 1* to
*Line 5* (**1** to **5**), one for each line the engine shows (*Engine lines* sets how many). To
see where a line leads without playing it, as you would step through a variation of the game:

| | Both apps | Desktop app, with the mouse |
|---|---|---|
| Show a line, at its first move | *Line 1* … *Line 5* (**1** … **5**), or **Enter** on its row of the table | A double-click on its row |
| Next / previous move of the line | **→** / **←** on the moves, **Home** / **End** its first / last move | **◀ ▶** on the moves |
| Play the line up to the move shown | *Play this line*, or **Enter** on the board | A click on it |
| Back to the game | *Back to the game*, *Games*, **Esc**, or **←** on the line's first move | A click on it |
| Another line | Its button or its row | The same |

*Play this line* and *Back to the game* show among the buttons while a line is shown (also in
**Shift+F10** and **F9**); **Enter** on the board plays the line, as before. **Esc** goes back to the game, as *Games* does
while a line is shown, and from the game to the table.

<picture><source media="(prefers-reduced-motion: reduce)" srcset="../screenshots/gui-chess-engine-line.png"><img src="../screenshots/gui-chess-engine-line.gif" alt="The Opera Game in the desktop app at 15...Nxd7 with Stockfish's three lines: 1 shows the first line's first move on the board, the right arrow steps on to the mate, Esc goes back to the game; then 2 shows the second line and the right arrow steps through three of its moves, the line's moves lit as they are shown, and Esc goes back"></picture>

<!-- screenshot: gui-chess-engine-line.gif: the Opera Game in the desktop app's games window in blocks at 15…Nxd7 with Stockfish's three lines: 1 shows line 1's first move on the board, the right arrow on the moves steps on to the mate, Back to the game; then 2 and three steps of line 2, the line under the view saying Line 2, move 3 of 8; and its first frame as gui-chess-engine-line.png -->

What you see: the board shows the line's position with its last move marked, and the line's
evaluation stands in the heading and on the bar. The line under the view says where you are:
*Line 2, move 3 of 8*, with what steps it and what plays it. The game's moves stay where they
were, and the engine stays on the game's position: it is not asked about the line's positions,
so the lines do not change under you while you step through one.

**Playing the line** (*Play this line*) plays its moves up to the one shown as if you had played
them on the board: where they are the game's own moves, the game steps on; from the first move
that is not, they join the move tree as [your line](#your-line).

*Notation*, *Flip* and a piece picked without a move played keep the line shown. Anything that
changes the game's position (a move, another step, another game) goes back to the game first. Before the engine has answered there are no line
buttons, and *Best move* says *The engine has no move for this position yet*.

## Analysing a whole game

*Analyse game* among the buttons (**g**, also in **Shift+F10** and **F9**) has the
engine evaluate every position of the game's main line, one after another in the background,
for *Analysis time a move* (half a second unless set): a game of 40 moves takes about 40
seconds. It is there for a game of a games file, not for an EPD position or a book. You can step
through the game, play on or open the engine meanwhile; *Analysing the game: 12 of 40 moves* on
the line under the view says how far it is. The button says *Stop* while it runs and stops it;
what is done so far stays.

What it shows, the same in both apps (the terminal app draws the pictures in half blocks):

| | |
|---|---|
| The evaluation of the position on the board | The bar beside the board, White's share from the bottom (from the top when flipped), and the evaluation in the heading: *White to move · +0.35* |
| The move shown | Under the game's parts: its evaluation, its mark and the engine's best line there: *+1.20 ? ♘xe5 dxe5* |
| The game | A graph: White's share after each move (light below, dark above), the move on the board marked by a line, and each marked move a tick at the bottom: red for `??`, orange for `?`, yellow for `?!`. Each point goes to its move: a click (desktop app), or **Tab** to the graph, **←** **→** to the point (its move and evaluation show under it) and **Enter** |
| Every move | A table of the analysed moves, each with its evaluation and its mark; **Enter** on a row (desktop app: a double-click) goes to that move |
| The marks | `?!`, `?`, `??` and `!?` after the moves in the move tree |
| When it is done | *Stockfish 17.1: the game analysed, 5 moves marked* on the line under the view |

The bar and the evaluation show the game's analysis when there is one; else the engine's
evaluation of the position on the board, when it has one; else the evaluation the game itself
gives after the move, in a `[%eval 1.50]` comment (a ChessBase database's annotations, a lichess
export). So a game that comes with its evaluations shows them as you step through it, with no
engine.

**How a move is marked.** By how much it lowers the engine's evaluation for the side that played
it, from the position before to the position after, each counted up to ten pawns either way (so
winning a little less in a won game is no mistake):

| Lost | Mark |
|---|---|
| Half a pawn (50 centipawns) or more | `?!`, an inaccuracy |
| A pawn (100) or more | `?`, a mistake |
| Three pawns (300) or more | `??`, a blunder |
| Nothing, but it was the engine's best move, its second choice is three pawns (300) worse, and the side was not already three pawns up | `!?`, the only move that holds |

A mark the file itself gives a move (`!`, `?`, `!?` …) is kept, and the engine's is not added to
it. A mate counts as more than ten pawns, a nearer one more than one further off.

**Kept per game.** A game analysed once comes back at once the next time, from Coxswain's cache
folder (`chess/` under it), as long as the engine, *Analysis time a move* and the moves are the
same. Another engine or time analyses it again.

**Save as annotated PGN** (**w**, among the buttons of a game of a games file) works once a
move is analysed, while the analysis still runs too, as before; before that it says *Analyse
the game first (g)*. It proposes a
new file next to the game file, shown and saved as *Save as new PGN*'s is,
`games annotated.pgn` (then `games annotated (2).pgn` …), never over a file: the game with its tags (`Annotator` set to the engine),
its moves, variations and comments as they are, and on each analysed move its mark as a NAG, its
evaluation as `{[%eval 0.35]}`, and for a move marked `?!`, `?` or `??` the engine's line as a
variation. Other chess programs (Lichess, Scid, ChessBase) show the evaluations and marks from it.

![The Opera Game analysed in the desktop app, at 15.Bxd7+: the evaluation bar beside the board almost all white, +8.72 under the board, the graph of the game below with the line at this move and ticks under the eight marked moves, the marks ?!, ? and ?? after the moves, Analyse game and Save as annotated PGN under the board, Stockfish 17.1: the game analysed, 8 moves marked](../screenshots/gui-chess-review.png)

<!-- screenshot: gui-chess-review.png: the Opera Game analysed in the desktop app's games window in blocks at 15.Bxd7+: the evaluation bar almost all white, White to move · +8.72 in the heading, the graph with the line at this move, the table of analysed moves with their marks, ?!, ? and ?? in the move tree, Analyse game and Save as annotated PGN among the buttons, Stockfish 17.1: the game analysed, 8 moves marked on the line under it -->

![The same in the terminal app, its pieces in block characters: +8.89 and the bar under the board, the row of bars for the game below it with this move highlighted, the marks after the moves, Stockfish 17.1: the game analysed, 9 moves marked above them](../screenshots/tui-chess-review.png)

<!-- screenshot: tui-chess-review.png: the same in the terminal app (Classic blue) full screen in blocks: the bar and the graph in half blocks, the heading with the evaluation, the table of analysed moves, the marks in the move tree, Stockfish 17.1: the game analysed, 9 moves marked on the line under it -->

## Positions remembered

Each position the engine analyses, on the board (**a** or *Engine*) or as part of a whole game
(*Analyse game*, **g**), is kept in Coxswain's cache folder, in `chess/positions/` under it,
with the engine and its settings. Both apps share it.

- **Stepping back** to a position the engine has seen shows its lines at once, with the same
  engine name and depth as before; the engine is not asked again.
- **A reviewed game:** each position the game review analysed shows its evaluation and best line
  in the engine's table at once, marked *from the game review, looking deeper…* after the engine's
  name and depth. Meanwhile the engine looks at the position with your live settings, and its
  answer replaces the review's when it comes. The next visit shows that answer at once.
- **Another game through the same positions** (the same opening) is not analysed again for them,
  live or in a game review.

A position is the same when its pieces, side to move, castling rights and en passant square are
the same; the move counters do not count, so a position reached at another move number is the
same position. (So near the fifty-move rule, a position kept from earlier in the game shows the
evaluation it had then.) Another engine, another limit (*Engine stops after*, its time, depth or positions),
another number of *Engine lines* or another engine option is another analysis, made afresh.

At most 3000 positions are kept (2 to 11 KB each, so under 40 MB); past that the oldest go. *Settings
→ Games → Game review* says where they are, under *Positions remembered*, in both apps; *Settings
→ Disk use* clears them with the rest of `chess/` ([Disk use](../reference/disk-use.md)). Nothing
is sent anywhere.

## Settings and config.toml

*Settings → Games*, in both apps (*Chess engines* and *Game review*):

| Setting | `config.toml` | Values |
|---|---|---|
| *Chess engine on* | `[chess] analysis` | `false` (default): the engine is asked only after **a** or *Engine*; `true`: as soon as a game opens |
| *Chess engines* | `[chess] engine` | The known engines to choose from ([Choosing an engine](#choosing-an-engine)) |
| *Chess engine* | `[chess] engine` | A program's name or a path (`~` is your home folder); empty (default): `stockfish` when it is installed |
| *Engine options* | `[chess.engines."<engine>"]` | The engine's own options, after *Test engine* ([The engine's own options](#the-engines-own-options)) |
| *Engine stops after* | `[chess] engine_limit` | `"time"` (default), `"depth"` or `"nodes"` ([How long the engine thinks](#how-long-the-engine-thinks)) |
| *Engine time (ms)* | `[chess] engine_time` | How long the engine thinks about a position: 100 to 60000, default `1000` |
| *Engine depth* | `[chess] engine_depth` | How many half-moves deep it looks: 1 to 99, default `20` |
| *Engine positions* | `[chess] engine_nodes` | How many positions it searches: 1000 and up, default `1000000` |
| *Engine lines* | `[chess] engine_lines` | How many of its best lines are shown: 1 to 5, default `3` |
| *Whole-game analysis stops after* | `[chess] review_limit` | The same for a whole game: `"time"` (default), `"depth"` or `"nodes"` |
| *Analysis time a move (ms)* | `[chess] review_time` | How long the engine thinks about each position when a whole game is analysed: 100 to 10000, default `500` |
| *Whole-game depth* | `[chess] review_depth` | 1 to 99, default `14` |
| *Whole-game positions* | `[chess] review_nodes` | 1000 and up, default `300000` |

```toml
[chess]
analysis = true
engine = "~/engines/stockfish"
engine_time = 3000
engine_lines = 1
review_limit = "depth"
review_depth = 16

[chess.engines.Stockfish]
Threads = 2
```

*Engine* (**a**) in the view turns the engine on or off for now; *Chess engine on* sets what a
view starts with.

## Questions

#### Where does Save as new PGN put a game from an archive?

It asks, when you save the line shown: beside the archive (the default), in another folder, or
inside the archive when the archive can be written. No file is ever written over
([A game from inside an archive](#a-game-from-inside-an-archive)).

#### Does playing a move change my PGN file?

No. Your moves join the move tree in the view only, and go when you open another game or go
back to the table. *Save as new PGN* (**s**) proposes the game up to the move shown as a new
file next to the game file; the game file is never written to.

#### Why does it say no chess engine was found?

Coxswain uses an engine installed on this computer and never downloads one. Install Stockfish
(the line under the view names the command for your system), or choose another in *Settings →
Games → Chess engines*, which shows each known engine's install line. When it is installed
outside your PATH, name its path in *Chess engine*.

#### I downloaded Stockfish into my Downloads folder: why is it not used?

Coxswain never looks for an engine in your Downloads folder, on any system: whatever lands there
would run as the engine without you choosing it. Until one is found, the line under the view says
*No chess engine found* and names *Settings → Games → Chess engine*. Move the program to a
folder on your PATH (on Windows it is then found under its long name too,
`stockfish-windows-x86-64-avx2.exe`), or type its path in *Settings → Games → Chess engine*
(desktop app) or the *Chess engine* row of the terminal app's Settings (**F12**, then *Games*).

#### How do I play a move in the terminal app?

Press **m** (*Play a move*), type the move (`Nf3`, `e4`, `O-O`, or `g1f3`) and press **Enter**.
On the board the arrows step through the game, as they always have.

#### Why did my move not start a line?

It is the move the game plays there, or one of its variations: Coxswain steps to it in the game
instead. Play another move to start your line.

#### How do I look through one of the engine's lines without playing it?

Press *Line 1* to *Line 5* (**1** to **5**) for that line, or **Enter** on its row of the engine's
table. The board shows it while the game stays where it is; **→** **←** on the moves step through
it, *Play this line* plays it up to the move shown, *Back to the game* goes back. See
[Stepping through an engine line](#stepping-through-an-engine-line).

#### Does the engine think about the line I am stepping through?

No. It stays on the game's position, so its lines stay as they are while you step through one.
The evaluation in the heading and on the bar is the line's own. Back at the game, or once a line is played,
the engine is asked about the new position as usual.

#### How strong is the engine, and can I make it think longer?

As strong as the engine you installed: Stockfish at one second a move is far stronger than any
human. *Engine time (ms)* sets how long it thinks about each position, or *Engine stops after* →
*Depth* makes it look a set number of half-moves deep; the depth on the line shows how far it got.
More `Threads` and `Hash` in its options let it look deeper in the same time.

#### Can I make the engine weaker, to play against?

When it offers them: press *Test engine*, then set `UCI_Elo` (Coxswain turns `UCI_LimitStrength` on
with it) or Stockfish's `Skill Level` (0 is the weakest). Engines that offer neither play at full
strength.

#### Does Settings run the engines it lists?

No. It only looks whether each program is there. An engine runs when you press *Test engine*, and
when the games view asks it about a position.

#### How do I use Leela Chess Zero?

Install `lc0` (`brew install lc0` on a Mac, else from lczero.org) and download a network file from
lczero.org. Choose *Leela Chess Zero* in *Chess engines*, press *Test engine*, and type the
network file's path in its `WeightsFile` option. Without a GPU, set `Backend` to `eigen` or
`blas`.

#### Why is an option I set not used?

The engine does not list it, or the value does not fit it (a number outside its range, more
`Threads` than this computer has processors). Settings lists it under the engine's options with why
after *Test engine*, and the first analysis says *Options for … not sent* once a session. An option
set for one engine is never sent to another.

#### Can I play a game against the engine?

Not as a game with a clock: play your move, then *Best move* (**b**) plays the engine's best
reply, and so on. The move tree holds the game as your line, and *Save as new PGN* keeps it.

#### How are the ?, ?? and ?! marks decided?

By how much a move lowers the engine's evaluation for the side that played it: half a pawn is `?!`,
a pawn `?`, three pawns `??` (see [How a move is marked](#analysing-a-whole-game)). `!?` marks the
only move that holds: the engine's best, with its second choice three pawns worse.

#### Why does the engine answer at once on a position I saw before?

Each position it analysed, live or in a game review, is kept in Coxswain's cache (`chess/positions/`)
with the engine and its settings, so it shows at once with the depth it had then
([Positions remembered](#positions-remembered)). To have it think again, change a setting (a longer
*Engine time*, say: that is another analysis), or clear `chess/` in *Settings → Disk use*.

#### Why does the engine's table say *from the game review, looking deeper…*?

The game was analysed as a whole (*Analyse game*, **g**), so the review's evaluation and best line for this
position show at once. The review thinks for *Analysis time a move* (half a second unless set) and
asks for two lines; the live analysis meanwhile thinks with your *Engine* settings, and its lines
replace the review's when they come.

#### How much disk do the remembered positions take?

At most 3000 positions, under 40 MB, in `chess/positions/` in Coxswain's cache folder; the oldest
go first. *Settings → Games → Game review* shows the folder; *Settings → Disk use* clears it.

#### Why does analysing a game take so long?

Each position gets *Analysis time a move* (half a second): a game of 60 moves, 120 positions, takes
a minute. Set it lower for a quick look, higher for deeper marks. A game analysed once comes back at
once.

#### Does the engine slow the computer down?

It uses one processor core (more when you set its `Threads`) for *Engine time* each time the
position changes, then stops, and the same while a game is analysed. Nothing runs while *Engine* is
off and no game is being analysed.

---
[← Previous: Game pieces in the terminal](game-pieces.md) · [Next: Chess: position index and opening tree →](chess-positions.md)
