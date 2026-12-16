[← README](../../README.md) · [Docs index](../README.md) · [The preview pane](README.md)

# Chess: position index and opening tree

A [games table](chess.md) can get a **position index**: every position its games reach in their
first 15 or 30 moves, or in the whole game, each with the games that reach it and the move each
played there. With it, the board shows the **opening tree** of the position on it: each next
move with its number of games, how often White won, drew or lost after it, the average Elo and
the best-rated player of the side making it, and the first and last year it was played. A move
picked plays it and the tree follows; **List them** cuts the games list to the games that reach
the position. Both apps have it, in the same view ([Previews in blocks](blocks.md)). It is off
until you ask for it: building an index reads every game once and takes room on the disk.

![The desktop app's game view on a club database with a position index, Tree on: after 1.e4 c5 2.Nf3, 1733 games reach the position, and Black's replies d6, e6 and Nc6 each show their games, a White · draw · Black bar with per cents, the average Elo, the years 1996–2025 and the best-rated player, with List them above](../screenshots/gui-chess-tree.png)

<!-- screenshot: gui-chess-tree.png: the desktop app's games window in blocks on a club database with a position index, Tree on, after 1.e4 c5 2.Nf3: the index's state above the tree, Black's replies d6, e6 and Nc6 with their games, White·draw·Black %, average Elo, years and best player, List them among the buttons -->

![The terminal app's game view on a club database with a position index, t pressed: after 1.e4 c5 2.Nf3, the opening tree in place of the moves, 1733 games reach the position, Black's replies d6, e6 and Nc6 with their games, White · draw · Black per cents, average Elo, years and best player, e6 chosen, and the tree's keys below](../screenshots/tui-chess-tree.png)

<!-- screenshot: tui-chess-tree.png: the terminal app (Classic blue) full screen in blocks on the same database after t: the tree's table beside the board with d6, e6 and Nc6, e6 under the cursor, the buttons [t] Tree, List them, [i] Build position index, [I] Remove -->

- [Building the index](#building-the-index)
- [The opening tree](#the-opening-tree)
- [The games reaching a position](#the-games-reaching-a-position)
- [Transpositions](#transpositions)
- [When the database changes](#when-the-database-changes)
- [Room on the disk](#room-on-the-disk)
- [Settings and config.toml](#settings-and-configtoml)
- [Questions](#questions)

## Building the index

Every games table of chess games can have one: a PGN file (also `.pgn.gz`, `.pgn.zst` and a PGN
file inside an archive), a SCID database (`.si4`, `.si5`), a ChessBase database (`.cbh`, `.cbv`),
and xiangqi games (DhtmlXQ, or a PGN file that says it holds xiangqi). Draughts, shogi and bridge
tables have none.

The same in both apps: buttons above the games list (and beside the tree), and the line under
the list says where the index stands.

| | Button (key) | The line under the list |
|---|---|---|
| Build one | *Build position index* (**i**) | *Build position index (≈ 3.2 GB, ≈ 4 min)* |
| While it is built | *Stop* (**i**) | *Building position index: 42 %* |
| Once it is there | *Remove* (**I**, Shift+I) | *Position index: 30 moves, 3.2 GB* |

The line says what the index will take before it starts: about how large it will be on the disk
and about how long it takes, worked out from the games' lengths in the table. It is built in the
background: the table, the games and everything else go on as before, and the tree is there the
moment it is done. Closing the view does not stop it; *Stop* (**i**) does, and keeps nothing.
Quitting the app stops it too. A file opened to pick it for another program (`--pick`) builds
none.

Only a game's main line is read, up to the first move that cannot be played or a null move
(`--`). How far into each game it reads is *Settings → Games → Position index → Position index depth*:
15 moves, 30 moves (the default) or the whole game. A move is White's and Black's together, as
in a game's move numbers: 15 moves are the first 30 half-moves, 30 moves the first 60. *Position
index for every games table* builds one for each games table you open, without the button.

On a database of 12.3 million games (a 12 GB PGN file), at 30 moves, the index took about three
minutes on a 16-core machine and 6.1 GB: see [Room on the disk](#room-on-the-disk).

A ChessBase or SCID database and a PGN file over 256 MB inside an archive have their games read
by several threads at once: on 6 million games, the ChessBase database and the PGN file in a 7z
took about as long as the plain file. A `.pgn.gz` or `.pgn.zst` file is read by one thread,
front to back: on the same games a `.pgn.gz` took about as long, a `.pgn.zst` about half a minute
longer.

## The opening tree

On a game's board, *Tree* (**t** in both apps) shows the opening tree of the position on the
board, beside the board under the game's parts: a line with where the index stands, the tree's
title, *Opening tree: 1733 games reach this position* (with *out of date, …* after it while the
index is [out of date](#when-the-database-changes)), then a table:

| Column | What it says |
|---|---|
| Move | The next move, in figurines or letters as the moves are shown |
| Games | How many games played it here |
| White·draw·Black % | Of those games, how many White won, drew and Black won: a bar of ten (`█` White, `▒` drawn, `░` Black), then in per cent |
| Elo | The average Elo of the player who made the move, of the games that give one |
| Years | The first and last year it was played |
| Best player | The best-rated player who made it, with that Elo |

The most played move is first. The player and the Elo are always the side making the move:
White's for a White move, Black's for a Black move, whatever move order the game took to get
there.

| | Both apps | Desktop app, with the mouse |
|---|---|---|
| Play a move of the tree | **Tab** to the tree, **↑ ↓** to the move, **Enter**: it is played on the board as a move of yours would be (the game's own next move is stepped to; any other joins the move tree as [your line](chess-play.md#your-line)), and the tree follows | A double-click on it |
| Step through the game | **← →** and the other keys of the moves; the tree follows | **◀ ▶** on the moves |
| Hide the tree | *Tree* again (**t**), or **Esc** (*Games*), which closes the tree before it leaves the game | A click on *Tree* |

A position past the index's depth says *Past the index's depth (30 moves): no next moves*; one
no game goes on from says *No game goes on from here*. Xiangqi games have a tree too, its moves
in ICCS (`h2e2`): **Enter** on one (desktop app: a double-click) plays it on the xiangqi board,
and the tree follows ([Xiangqi games](xiangqi.md#a-game-on-the-board)).

## The games reaching a position

*List them* among the buttons while the tree is shown (**l**, also in **Shift+F10** and **F9**)
goes back to the games list, cut to the games that reach the
position on the board, whatever their move order. Their numbers are read from the index in the
background, thousands at a common position: the line under the list says *Loading…* until they
are in. The other filters, the sort and **Enter** work as always. The line under the list says *Only the games reaching the tree's position*; *Show all
games* among the buttons shows all again, and *Clear filters* (**c**) clears it with every other
filter. While the index is [out of date](#when-the-database-changes), *List them* cannot be
pressed, and the list cut to a position shows no games.

## Transpositions

A position is the same whatever move order led to it: 1.d4 Nf6 2.c4 e6 and 1.c4 e6 2.d4 Nf6 meet,
and the tree after either has every game of both. A position is told by its pieces, the side to
move, the castling rights and an en passant capture that can be made (a Zobrist key, as
Polyglot books have them). The same pieces with the other side to move are another position, and
so is one where a side can no longer castle.

## When the database changes

When the file changes, the index is out of date. A new one is built in the background, at the
old one's depth, as soon as the table is open, whether or not *Position index for every games
table* is on. Until it is done, the tree is still shown from the old index, marked *out of date,
built again in the background; its games open from the tree once that is done*: its numbers of
games, the White · draw · Black per cent, the average Elo, the years and the best players are
those of the database before it changed. When the file changed other than by growing, the best
players are not shown, nor the per cent, Elo and years of a position that fewer than 32 games
reach: those are read from the games' rows, which now hold other games. Its games are not
opened from it: *List them* cannot be
pressed, and a games list cut to a position shows no games,
since the old index's game numbers would now point at other games. When the new index is done,
it takes the old one's place, the old one is removed, and *List them* is back. A PGN file that
only grew (games added at its end) keeps the old index's games and reads only the new ones, and
the last old one again. Any other change reads every game again. Whether a file only grew is
told by its last 64 KB before the old end: an edit further up that keeps the file's length,
made together with games added at the end, is not seen, and the edited game keeps its old
entries until the index is built anew (*Remove*, then *Build position index*).

## Room on the disk

An index takes about 9 bytes for each position of each game it reads, so about 0.5 KB a game at
30 moves. It is kept in the cache folder's `positions/`, apart from the games tables. The games
tables' limit of 4 GB does not count it, and nothing prunes it: it stays until you remove it,
or until its database file is gone from a folder that is still there, which *Disk use* finds when
it lists them (a disk that is not plugged
in keeps its indexes; an empty folder where a network share or a disk is mounted does not).

*Settings → Privacy and updates → Disk use* (`coxswain --disk`) has a row for each index,
`positions/<file name>`, with *Remove*. *Clear everything that can be built again* leaves the
indexes, as building one again takes minutes. An index is removed only per database: by that
row's *Remove*, by *Remove* in its games list (**I**), or when its database
file is gone. Turning *Position index for every games table* off removes none. A build cut short by quitting leaves
nothing: its half-made index is removed as Coxswain quits. One cut short by a crash is removed at
the next start of either app. One still being built, by this or another Coxswain, is left alone
however long the build takes.

Measured on a 16-core machine on a database of 12.3 million games (a 12 GB PGN file):

| Depth | Built in | On the disk | Memory while it is built |
|---|---|---|---|
| 15 moves | 2 min 9 s | 2.8 GB | 290 MB |
| 30 moves | 3 min 11 s to 3 min 29 s (two runs) | 6.1 GB | 300 MB |
| The whole game | 4 min 55 s | 8.9 GB | 300 MB |

It uses up to half the computer's cores (eight at most); the memory is the same for a database of
any size, but for 8 bytes a game. A tree is read in 10 to 30 ms, the start position's (all 12.3
million games) too; the games list cut to the games after 1.e4 e5 (1.7 million of them) in under
a second. While it is built, the disk holds the sorted parts too, about as much again as the
index, removed once it is whole. The parts are merged straight into the index, on several
threads, so a first build has at most the parts and the index on the disk at once: twice the
index, not three times. A rebuild needs room for the old index as well, as it is used until the
new one is whole and only then removed: about three times the index. A rebuild of a file that
only grew copies the old index's entries for the games kept into a part of their own
(`runs/old`), nearly the size of the old index, instead of reading those games again; the three
times include it.

## Settings and config.toml

*Settings → Games → Position index*, in both apps:

| Setting | `config.toml` | Values |
|---|---|---|
| *Position index for every games table* | `[chess] position_index` | `false` (default): only a database whose *Build position index* is pressed gets one; `true`: every games table opened builds one in the background |
| *Position index depth* | `[chess] position_depth` | `"15"` or `"30"` (default) moves of each game, or `"all"`: the whole game |

```toml
[chess]
position_index = true
position_depth = "all"
```

`coxswain --settings=chess_positions` opens Settings there; `--settings=chess_position_index` and
`--settings=chess_position_depth` at each option. A change of the depth is used only by a new
index: one already there keeps its own depth, which the games list shows, also when it is built
again after its database changed. To have an index at the new depth, remove it and build it
again.

Turning *Position index for every games table* off deletes no index: each stays until you remove
it. An index you removed by hand is not built again by that setting until its database changes;
*Build position index* builds it at once.

## Questions

#### Why does the tree say there is no position index?

The database has none yet: the index is built only when asked for. Press *Build position index*
among the games list's buttons (**i**), or turn on *Settings →
Games → Position index for every games table*.

#### Does building the index change my file?

No. It reads every game once and writes the index into the cache folder; the database is never
changed.

#### How large will the index be, and how long will it take?

The button says it before it starts, from the games' lengths: about 9 bytes for each position
read, so about 0.5 KB a game at 30 moves, and roughly a minute for a million games on a
four-core computer. 15 moves takes about half of that, the whole game about half as much again.

#### Why is the best player not the one I expected?

The best player and the average Elo are those of the side making the move: White's for a White
move, Black's for a Black move. A game without an Elo for that side is not counted in either.

#### Why do two move orders show the same tree?

They reach the same position: the index finds a position by its pieces, the side to move, the
castling rights and an en passant capture, not by the moves that led there.

#### Does the index go when I clear the cache?

*Clear everything that can be built again* leaves it, since building it again takes minutes. Its
own row in *Disk use* removes it, and so does *Remove* (**I**) in the games
list. It also goes when its database file is gone, the next time *Disk use* lists the indexes.

#### What happens when I add games to my PGN file?

The index is marked out of date and built again in the background as soon as its table is open;
the old tree is shown meanwhile, without *List them*. A file that only grew reads only the games
added.

#### Why can I not open a game from the tree while it says out of date?

The index is of the database as it was before it changed, and its games are known by their
place in the file. After a change those places can hold other games, so a game opened from the
old index could be the wrong one. The tree still shows the old counts, results, Elo, years and
players, but *List them* waits until the new index is in, which happens by itself in the
background while the table is open; a list cut to the position shows no games until then.

#### Can I play a xiangqi move from the tree?

Yes. **Tab** to the tree, **↑ ↓** to the move and **Enter** (desktop app: a double-click) plays
it on the xiangqi board: the game's own next move is stepped to, any other starts your line,
shown in the heading ([Xiangqi games](xiangqi.md#a-game-on-the-board)), and the tree shows the
new position.
The move is played as the games have it; it is not checked against the rules.

#### Why does a deep position show games but no moves?

It is past the index's depth: an index of 30 moves knows the positions up to move 30 and the
games that reach them, not the moves after. *Position index depth* set to the whole game, and
the index built again (remove it, then build it), has them all.

---
[← Previous: Chess: playing on and the engine](chess-play.md) · [Next: Go games →](go.md)
