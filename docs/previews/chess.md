[← README](../../README.md) · [Docs index](../README.md) · [The preview pane](README.md)

# Chess games

A **PGN** file holds chess games: who played, where and when, and every move, often with
variations and comments. A **SCID database** (`.si4` with its `.sg4` and `.sn4`, or SCID 5's
`.si5` with its `.sg5` and `.sn5`) holds the same, in SCID's own files. Coxswain shows either as a **table of games** you can filter and sort,
and each game as a **board with its moves**, stepped through move by move. **EPD** and **FEN**
files hold positions; Coxswain shows each on the board. A **Polyglot opening book** (`.bin`)
adds its moves for each position, with their weights. A **ChessBase database** (`.cbh`) is
read like a PGN file. Both apps have it. Coxswain reads the
files and never changes them: you can [play on from any position and ask an installed
engine](chess-play.md), and your moves are saved only as a new file when you ask. The view is
made of parts, the same in both apps ([Previews in blocks](blocks.md)): the table of games, the
board, the moves, the whole move tree, the buttons; **Tab** goes from one to the next. Go games (SGF),
draughts games (PDN), xiangqi games (PGN with `[Game "Chinese Chess"]`, and DhtmlXQ), shogi games (KIF, CSA) and bridge
deals (PBN) have pages of their own: [Go games](go.md), [Draughts games](draughts.md),
[Xiangqi games](xiangqi.md), [Shogi games](shogi.md), [Bridge deals](bridge.md).

<picture><source media="(prefers-reduced-motion: reduce)" srcset="../screenshots/chess.png"><img src="../screenshots/chess.gif" alt="Morphy's Opera Game of 1858 in the desktop app's chess window: the board in the Cyber theme's greens, the moves beside it in figurines, the moves stepped through with the right arrow key until the mate on d8"></picture>

<!-- screenshot: chess.gif: the Opera Game in the desktop app's games window in blocks (Cyber): the board, the heading with the players and event, the moves and the move tree beside it, the moves stepped through with the right arrow key on the moves until the mate on d8; and its first frame as chess.png -->

![The terminal app's game view: the board on blue squares, its pieces drawn from block characters, white with a dark outline, the moves beside it in figurines with a variation in brackets, the key line below](../screenshots/tui-chess.png)

<!-- screenshot: tui-chess.png: the terminal app (Classic blue) with the Opera Game full screen in blocks: the board with figurines, beside it the heading, the tags, the moves, the move tree with a variation in brackets, the buttons with their keys, the key line below -->

- [Using it](#using-it)
- [The table of games](#the-table-of-games)
- [Large databases](#large-databases)
- [A game on the board](#a-game-on-the-board)
- [EPD and FEN positions](#epd-and-fen-positions)
- [Opening books](#opening-books)
- [Notation and the board](#notation-and-the-board)
- [SCID databases](#scid-databases)
- [Finding games](#finding-games)
- [ChessBase databases](#chessbase-databases)
- [Files it reads](#files-it-reads)
- [Settings and config.toml](#settings-and-configtoml)
- [Questions](#questions)

## Using it

**Desktop app.** Put the cursor on a `.pgn`, `.pgn.gz`, `.pgn.zst`, `.si4`, `.si5`, `.cbh`, `.cbv`, `.epd` or `.fen` file, or
a `.bin` file that is a Polyglot book, and the preview pane (**Space**) shows its games,
positions or book moves. **Enter**, a double-click, **⤢** at the top right, **Alt+K**
or *Open games* in the action menu (**Shift+F10**) and the command list (**F9**) open it in a
window of its own; **Esc** closes that window.

**Terminal app.** **Enter**, **F3** or **Alt+K** on the file opens it full screen; so does *Open games* in
the action menu (**Shift+F10**) and **F9**. **Esc** closes it.

**Inside an archive.** A games file inside a zip, 7z, tar or another archive opened as a folder,
nested ones too, opens the same way: **Enter** in both apps, **F3** in the terminal app, the
preview pane in the desktop app. A PGN file (also `.pgn.gz` and `.pgn.zst`), a draughts, shogi
or bridge file and a DhtmlXQ game are read as they are unpacked, with no copy on the disk: the
table fills while the archive is read, and a game far into a big file is found by unpacking the
file again from its start (the way a packed PGN file is read). An opening book and a Go file up
to 64 MB, and an EPD or FEN file of any size (its first 16 MB, as outside), are unpacked into
memory whole and read there, also with no copy on the disk: a book is looked up at each position
and a Go game read at its place in the file, which an unpacker cannot jump to. A SCID or
ChessBase database is read from a copy Coxswain takes out of the archive, with the files beside
it under the same name: it is read in pieces from several files, here and there in each. So is a
`.cbv` (it holds its own), a book or Go file over 64 MB, and a locked file once its password is
given ([What Enter and F3 do](../commands/opening-files.md#what-enter-and-f3-do)).

A PGN file over 256 MB inside an archive (a 7z, a zip, a tar) is not copied out: it is read
as the archive unpacks, into the table of games ([A large PGN file in an archive](#a-large-pgn-file-in-an-archive)).

While the cursor is on a chess file the command line (the status bar in the desktop app) says
*Enter: Open games* (*Enter: Open positions* on an EPD or FEN file, *Enter: Open opening book*
on a book, *Enter: Open opening book, if it is one* on a `.bin` inside an archive), and the first few times also *Alt+K opens its games: a table, then a board with
every move*. A file of one game opens on its board; **Esc** there closes it in the terminal app. **F1** → *Features* → *Chess games* has the
questions below, and **F1** while a games file is open lists *This preview*: its keys and its
buttons, each with its key ([Buttons, the menus and F1](blocks.md#buttons-the-menus-and-f1)).

**Find hits and other files.** A game Find found opens on its board: in the desktop app in the
preview pane, in the terminal app full screen. A game *Find this position* found in another file
opens that file at the game: in the desktop app in a window of its own, in the terminal app full
screen.

## The table of games

| Column | What it shows |
|---|---|
| **#** | The game's place in the file |
| **White**, **Black** and their **Elo** | The players and their ratings, from the `White`, `Black`, `WhiteElo` and `BlackElo` tags |
| **Result** | 1-0, 0-1, ½-½ or * |
| **Date**, **Event** | From the `Date` and `Event` tags |
| **ECO**, **Opening** | The file's own `ECO` and `Opening` tags; without them, the name of the longest line of a table of about 3,400 openings that the game's first moves follow, else the name of its ECO code |
| **Moves** | How many full moves the main line has |

The table fills while the file is read: the line above it says *Games: 12,345 of 12,345 ·
reading, 40 %*. Only where each game starts and its tags are read, into a table kept on the
disk ([Large databases](#large-databases)), and a game's moves are read only when you open it.
Packed files (`.pgn.gz`, `.pgn.zst`) are unpacked as they are read; the game file itself is
never changed.

The line under the table says how many games show and how the table stands: *Games: 3 of 3 ·
sorted by # ↑*, with the filters, *reading, 40 %* while the file is read, and the position
index's state for a file that can have one.

**Filtering.** The same in both apps: the buttons above the table and the table's own filter.

| Filter | How | Key |
|---|---|---|
| *Player* (in White's or Black's name) | The table's filter | **/**, type, **Enter** |
| *Opening or ECO* (in the opening's name, or the start of its code: `C4` finds C40 to C49) | The button asks for it | **o** |
| *Years* (`1850-1900`) | The button asks for them | **y** |
| *Rating at least* (both players) | The button asks for it | **e** |
| The result (*Any result*, 1-0, 0-1, ½-½) | *Result* among the buttons goes to the next one, round again after ½-½; or the choice beside the buttons: **Tab** to it, **←** **→** (desktop app: pick one) | **r** |
| *Clear filters* | The button: all filters gone, the order kept | **c** |

A button that asks takes its line on the line above the key line (terminal app) or in a field
at the button (desktop app), which starts with the filter set now, to change; **Enter** sends
it, **Esc** drops it. The player filter's box shows the filter set, after going back from a
game too. In the desktop app a button's tooltip says what it does.

**Position index.** *Build position index* among the buttons (**i**) indexes the games'
positions, for the opening tree on a game's board and for the list cut to the games that reach
a position ([Chess: position index and opening tree](chess-positions.md)).

**Sorting.** Desktop: a click on a heading sorts by it, a second click reverses. Both apps: **S**
on the table sorts by the next column, again the other way ([Keys](blocks.md#keys)). Games with
no name in that column come last. Names sort by the language's alphabet
([Sorting](../panels/sorting.md)).

![The table of games in the desktop app's window: the filter fields above, three games of the 1850s with their players, result, date, event, ECO code and opening](../screenshots/gui-chess-games.png)

<!-- screenshot: gui-chess-games.png: the table of games in the desktop app's games window in blocks: the buttons Opening or ECO, Years, Rating at least, Clear filters and Build position index above, the result choice, three games of the 1850s with players, result, date, event, ECO code and opening, the state line under it -->

**Opening a game.** **Enter** on its row (desktop app: a double-click too). The game is read
in the background: the line under the view says *Loading…* until its board shows, which can
take a moment for a game far into a packed file or an archive. In the window (**Alt+K**) the
table has the keys at once; in the preview pane click the table first, and **Esc** there gives
the keys back to the panels.

## Large databases

A database of millions of games, a PGN file of many gigabytes (Lumbra's Gigabase, 12.3
million games in 12 GB) or a SCID or ChessBase database, opens the same way as a small file,
in the same memory. The table of games is not held in memory: it is kept on the disk, in the
cache folder (`chess/tables/`, [Where things are kept](../reference/where-things-are-kept.md)),
52 bytes a game, with the players', events' and openings' names beside it. What stays in memory
is the order shown: 4 bytes a game the filters let through (8 while it is sorted).

- **The first time**, the file is read once from start to end, and the table fills as it goes:
  its first rows show as soon as the first few thousand games are read, and you can filter,
  sort and open games before it is done. *Games: 1,200,000 of 1,200,000 · reading, 9 %* above
  the table says how far it is.
- **The next time**, the same file unchanged opens at once from the table kept: the line says
  *Games: 12,294,960* with no *reading*, and the file is not read again.
- **Opening a game** reads only that game, where it starts. In a `.pgn.gz` file, and a
  `.pgn.zst` made of several frames, the first reading notes places every few MB from which it
  can be unpacked again, so a game far into it is unpacked from the place just before it, not
  from the start.

**Measured** (Lumbra's Gigabase OTB, one PGN file of 12 GB, on a desktop with an SSD):
| | |
|---|---|
| Games | 12,294,960 (the table in memory before stopped at 10,000,000) |
| First rows shown | after 0.2 s |
| The whole file read | in 100 s, about 120 MB a second |
| Memory while it is read | 74 MB at most |
| Opened again | in under 2 ms: the file is not read |
| All games; a player (*carlsen*: 6,632 games); four filters at once | at once; 0.25 s; 0.33 s |
| Sorted by White, or by date | 0.4 s; 190 MB of memory while 12.3 million games are sorted |
| A game opened, the first, the middle or the last | under 6 ms |
| The table on the disk | 727 MB (610 MB of rows, 117 MB of names) |

A table goes by itself when its file changes (it is read anew the next time) or goes, when it
was not opened for 30 days, and when all tables take more than 4 GB (the ones opened longest ago
first, never the newest). A table that a crash or a stop cut short is never taken for a whole
one; it goes at the next open once the app that made it has ended (or, when that cannot be
told, after 10 minutes untouched). The table needs room in the cache folder (or, without one,
the temporary folder): where neither can be written, the file does not open. **Clear** on the *chess/* row of
[Disk use](../reference/disk-use.md) removes them all; each file is then read again the next
time it is opened. Both apps share the tables, and the terminal app and the desktop app read
them the same way.

## A game on the board

A game opens on its board, beside it the game's parts, top to bottom:

| Part | What it shows |
|---|---|
| The heading | The players with their ratings and the result (*Morphy, Paul – Duke Karl / Count Isouard 1-0*); the event, site, date and ECO code with the opening's name, joined by `·`; who is to move, with the evaluation when there is one (*White to move · +1.50*) |
| The evaluation bar | White's share from the bottom (from the top when the board is flipped), when the position has an evaluation: from the game's analysis, the engine, or the game's own `[%eval]` comment ([Analysing a whole game](chess-play.md#analysing-a-whole-game)) |
| The tags | Every tag of the game, its name and value |
| The moves | The line you are on, a step a move: *the start*, then each move; the one shown marked |
| The move tree | The whole game as a book writes it: move numbers, every variation in brackets, comments, annotation glyphs; the move shown marked, each move a link that goes to it |
| *Variations* | Where the position has more than one next move: the main move and the ones played instead of it, to choose one |
| The comment | The comment after the move shown |
| Beside them, when asked for | The opening tree or the book ([Opening books](#opening-books)), the engine's lines, the game's analysis, the games that reach the position ([Finding games](#finding-games)) |
| The buttons | Each with its key where it has one ([Keys on a game](#keys-on-a-game)) |

The board shows the position after the move you are on, the squares of that move marked. The
line under the view says *Game 12 of 345*.

![The Opera Game at 15.Bxd7+ in the desktop app: the bishop's move tinted on the board, the move marked in the list, the variation 15…Qxd7 in brackets after 15…Nxd7](../screenshots/gui-chess.png)

<!-- screenshot: gui-chess.png: the Opera Game at 15.Bxd7+ in the desktop app's games window in blocks: the bishop's move marked on the board, the heading, the moves with 15.Bxd7+ marked, the move tree with the variation 15…Qxd7 in brackets, the buttons -->

The move tree writes the moves as in a book: move numbers, each variation in brackets after the
move it replaces, comments, and annotation glyphs: `!`, `?`, `!!`, `??`, `!?`, `?!` on the move,
and `±`, `⩲`, `=`, `∞`, `+−` and the rest of the standard NAGs after it. A game's analysis adds
its marks to the moves the file gives none ([Analysing a whole game](chess-play.md#analysing-a-whole-game)).
Desktop app: a click on a move goes to it, through the variations on its way. Terminal app:
**Enter** on a line of the tree underlines its first move, **←** and **→** choose another move
of that line, and **Enter** again goes to it.

**Arrows and coloured squares.** A comment can draw on the board, as ChessBase and Lichess write
it: `[%csl Gd4,Re5]` colours squares and `[%cal Gb3f7]` draws arrows, in green (`G`), red
(`R`), yellow (`Y`) or blue (`B`). They show with the position of the move the comment follows
(a comment before the first move: the start position), and the comment shows its text without
them. Desktop app: the squares tinted under the pieces and the arrows drawn over them, with
heads. Terminal app: the squares tinted, and the arrows written under the board in their colours,
`→ b3–f7`. ChessBase's annotations come in this way ([ChessBase databases](#chessbase-databases)).

**ChessBase's evaluation profile.** A game ChessBase has analysed can carry `[%evp 0,53,31,…]`
in its first comment: the engine's score of every ply of the game, in hundredths of a pawn. The
comment shows its text without it; the profile itself is not drawn (an `[%eval]` after a move
is, on the bar beside the board).

![The Opera Game at 7.Qb3 read from an annotated ChessBase database in the desktop app: a green arrow from b3 to f7, f7 and b7 tinted red, the comment with the engine's evaluation beside the moves, and that evaluation on the bar beside the board and as +1.50 under it, with no engine running](../screenshots/gui-chess-cbh-notes.png)

<!-- screenshot: gui-chess-cbh-notes.png: the Opera Game at 7.Qb3 from an annotated ChessBase database in the desktop app's games window in blocks: a green arrow with its head from b3 to f7, f7 and b7 tinted red, the comment with the evaluation, the evaluation bar and White to move · +1.50 in the heading, no engine running -->

### Keys on a game

The view's parts take the keys of [Previews in blocks](blocks.md#keys): **Tab** and
**Shift+Tab** go from part to part, and what the arrows do depends on the part with the focus.
The board has the focus when a game opens.

| Part with the focus | Keys (both apps) | Desktop app, with the mouse |
|---|---|---|
| The board | **→** / **←** the next / previous move, **↓** / **↑** the next / previous variation of the move shown, **Home** / **End** the start / the last move of the line, **Enter** plays an engine line shown up to its move ([Stepping through an engine line](chess-play.md#stepping-through-an-engine-line)) | A click on a piece, then on a square ([Playing a move](chess-play.md#playing-a-move)) |
| The moves | **→** / **←** (also **↓** / **↑**) the next / previous move, **PgDn** / **PgUp** a page of moves, **Home** / **End** the start / the last move of the line, **Enter** shows the move | **⏮ ◀ ▶ ⏭** on the moves |
| *Variations* | **←** **→** choose the move to go on with | Pick one |
| The move tree | **↑ ↓** a line; **Enter** chooses its first move (underlined), **← →** another, **Enter** again goes to it | A click on a move |
| The buttons | **←** **→** a button, **Enter** presses it | A click |

The buttons, each also in the action menu (**Shift+F10**), the command list (**F9**) and F1's
*This preview*:

| Button | Key | What it does |
|---|---|---|
| *Games* | **Esc** | Closes what is open over the game first: the moves a typed move starts, the games found, an engine line or your xiangqi line, the tree or the book; then back to the table of games (a file of more than one game) |
| *Previous game*, *Next game* | **PgUp**, **PgDn** (while the board or the buttons have the focus) | The previous / next game of the table |
| *Flip* | **f** | Turns the board round |
| *Notation* | **n** | Figurines or letters ([Notation and the board](#notation-and-the-board)) |
| *Play a move* | **m** | Asks for a move and plays it; a beginning of several moves lists them to pick from ([Playing a move](chess-play.md#playing-a-move)) |
| *Find this position* | **p** | The games that reach the position ([Finding games](#finding-games)) |
| *Save as new PGN* | **s** | The game up to the move shown as a new file ([Save as new PGN](chess-play.md#save-as-new-pgn)) |
| *Clear* | **c** | Drops the moves you played, back to the game's own ([Your line](chess-play.md#your-line)) |
| *Tree* | **t** | The opening tree of the position, from the database's position index ([Chess: position index and opening tree](chess-positions.md)) |
| *Book* | – | The book's moves for the position, in a table ([Opening books](#opening-books)) |
| *Engine*, *Best move*, *Line 1* … *Line 5* | **a**, **b**, **1** … **5** | The engine on or off, its best move played, one of its lines shown ([The engine](chess-play.md#the-engine)) |
| *Analyse game*, *Save as annotated PGN* | **g**, **w** | The whole game analysed, and saved annotated ([Analysing a whole game](chess-play.md#analysing-a-whole-game)) |

A button shows only where it applies: *Tree* for a games file, *Book* when there is a book,
*Analyse game* and *Save as annotated PGN* for a game of a games file (before a move is
analysed, *Save as annotated PGN* says *Analyse the game first (g)*), *Clear* once you played a
move.
*Book* has no key: press it in **Shift+F10**, **F9** or F1, or **Tab** to the buttons and press
**Enter**. **Esc** on a game closes what is open over it, then goes back to the table (*Games*);
in a file of one game *Games* shows only while something is open, and **Esc** then closes the
view. On the table **Esc** closes the view
(desktop app: in the preview pane it gives the keys back to the panels). The buttons' letters and
**PgUp** / **PgDn** reach them while the board or the buttons have the focus; while the moves
have it, **PgUp** / **PgDn** go a page of moves ([Previews in blocks](blocks.md#keys)).

A move that cannot be played (a typing error in the file) stops the positions of its line
there: the heading says *14.Nxe5 could not be played: the positions of its line stop there*,
and the moves after it are still listed.

## EPD and FEN positions

Each line of an `.epd` or `.fen` file is a position. The file opens on its first position on the
board, as before; the line under the view says where you are, *Position 3 of 300*. With the
board or the moves focused, **→** / **←** go to the next / previous position and **Home** /
**End** to the first / last, as long as no move is played on the one shown (then they step
through your moves, until *Clear*, **c**). *Previous game* and *Next game* (**PgUp**, **PgDn**)
go from one to the next too. **Esc** (*Games*) shows the table of them, `#` and the position
(an EPD line's operations, else its FEN), and **Enter** shows one on the board. An EPD line's
operations (`bm Qxf7#; id "WAC.001";`) show as the position's comment, and the heading says
*White to move* or *Black to move*. A line that is no position says so, and the arrows pass it
over.

## Opening books

A Polyglot book (`.bin`) holds the moves of an opening repertoire: for each position, the moves
to play and how often (their weight). Engines and GUIs such as Cute Chess, Arena, Scid and
BanksiaGUI read and write them, and many chess sites and engine authors offer books to download.

**On a game's board.** When there is a book, a line beside the board lists its moves for the
position on the board, the eight heaviest, the heaviest first, each with its share of the weights: *Book
gm2600: e4 45% · d4 35% · ♘f3 12% · c4 8%*. A position the book does not know says
*Book gm2600: no moves for this position*. The moves follow the notation (figurines or
letters). It works on EPD and FEN positions too. *Book* among the buttons shows the book's
moves as a table instead (below).

**Which book.** The one *Settings → Games → Opening book* names (`[chess] book`, a path; `~`
is your home folder, a relative path starts from the game file's folder); when that is empty or
no book, the first `.bin` file in the game file's own folder that is a Polyglot book, by name.
A `.bin` file of a cloud folder that is online only is skipped, so looking for a book never
downloads it. Without either, no line is shown.

**A book on its own.** The preview of a `.bin` file that is a Polyglot book (desktop), and
**Enter**, **F3** or **Alt+K** on it (both apps, *Open games* in the action menu), show the board at the
start position and the book's moves for it in a table: each with its share in per cent (one
decimal), its weight, and its *learn* value when the book has one. *gm2600.bin · Polyglot opening book · 182443 entries* above
it says how big it is. Play a move to see the book's moves after it:

| | Both apps |
|---|---|
| Play a move of the book | **Tab** to the table, **↑** **↓** to the move, **Enter** (desktop app: a double-click too) |
| Play the book's first move | **→** on the moves at the end of the line |
| Back one move, to the start | **←**, **Home** on the moves |
| Flip, notation | *Flip* (**f**), *Notation* (**n**) |
| Close | **Esc** |

![The desktop app in the Cyber theme: openings.bin under the cursor in Documents/Chess, and in the preview pane the start position on the board, White to move, and under it Polyglot opening book · 12 entries with the moves e4 45.0 % 45, d4 35.0 % 35, ♘f3 12.0 % 12 and c4 8.0 % 8; the status bar starts Enter: Open opening book](../screenshots/gui-chess-book.png)

<!-- screenshot: gui-chess-book.png: the desktop app in the Cyber theme with openings.bin under the cursor and its preview in blocks: the start position on the board, the heading White to move, openings.bin · Polyglot opening book · 12 entries and the table of the moves e4, d4, ♘f3 and c4 with their shares; the status bar starts Enter: Open opening book -->

![The terminal app with a Polyglot book open (F3 on openings.bin) after 1.e4: the board with its pieces drawn from block characters, Polyglot opening book · 12 entries, the book's four replies c5, e5, e6 and c6 with their shares and weights, c5 chosen, and the key line](../screenshots/tui-chess-book.png)

<!-- screenshot: tui-chess-book.png: the terminal app (Classic blue) with openings.bin open full screen in blocks after 1.e4: the board with figurines, openings.bin · Polyglot opening book · 12 entries, the table of the replies c5, e5, e6 and c6 with their shares, c5 under the cursor, the buttons and the key line -->

A `.bin` file is taken for a book when its length is a whole number of 16-byte entries, its
first and last 64 entries are in key order and their moves are moves (it reads a few KB); any other `.bin` file
(firmware, a disk image) shows as before. A book is never loaded: each position's moves are
found by a binary search, about 20 reads of the file, so a book of gigabytes costs no memory.
Moves the book has for a position that cannot be played there (another position with the same
key) are left out.

## Notation and the board

**Figurines** (the default) write the pieces as ♔ ♕ ♖ ♗ ♘, the way chess books do: ♘f3,
♗xb5+, O-O, e8=♕. **Letters** use the piece letters of the app's language: Nf3 in English,
Sf3 in Danish, German and Swedish, Cf3 in French, Spanish and Italian, Pf3 in Dutch, Sf3 in
Polish (with H for the queen). The files themselves keep English letters, as PGN requires.

The board's colours come from the theme: Cyber's greens, Classic blue's blues. *Tournament,
green* and *Tournament, brown* give the usual club boards. The desktop app draws the pieces
as pictures: white pieces with a black outline and black pieces, clear around them so the
squares show through, the same on every theme. They are Uray M. János's set after Colin M.L.
Burnett's Wikimedia chess pieces, under CC BY-SA 3.0
([licence](../../gui/public/vendor/chess-pieces/LICENSE)); the rest of Coxswain is MIT. The terminal app draws the same
pieces from block characters, as large as the window allows, and on a small window uses the
chess characters of your font (♚ ♛ ♜ ♝ ♞ ♟), white and black, on coloured squares
([Game pieces in the terminal](game-pieces.md)).

*Notation* among the buttons (**n**) switches between figurines and letters for this view; *Settings →
Games → Move notation* sets what a view starts with.

## SCID databases

SCID (and Scid vs. PC) keeps a database as three files side by side: `club.si4` (the index:
a few bytes a game with its players, event, date, result, ratings and ECO code), `club.sg4`
(the games' moves) and `club.sn4` (the names). SCID 5 writes its newer format the same way, as
`club.si5`, `club.sg5` and `club.sn5`. Put the cursor on the **`.si4`** or **`.si5`** file and
open it as any PGN file: **Enter** in both apps, the preview pane (**Space**) or **Alt+K** in the desktop app, **F3** or
**Alt+K** in the terminal app, *Open games* in the action menu (**Shift+F10**) and **F9**. The
two files beside it are read with it, inside an archive too (they are copied out with it); on their own they show as other files do.

![A SCID database, club.si4, open in the desktop app's chess window: the table of its three games with Morphy, Paul – Duke Karl / Count Isouard first, their results, dates, events, ECO codes and openings, the filter fields above](../screenshots/gui-chess-scid.png)

![The first game of club.si4 on the desktop app's board at 3…Bg4, the comment after it in italics and the variation 15…Qxd7 in brackets, the buttons under the board](../screenshots/gui-chess-scid-game.png)

![The terminal app's table of the same SCID database: three games, Morphy's first and lit, the filter keys on the line below](../screenshots/tui-chess-scid.png)

<!-- screenshot: gui-chess-scid.png: club.si4 open in the desktop app's games window in blocks: the filter buttons and the result choice above, the table of its three games with Morphy, Paul – Duke Karl / Count Isouard first -->
<!-- screenshot: gui-chess-scid-game.png: the first game of club.si4 in the desktop app's games window in blocks at 3…Bg4: the comment after it, the move tree with the variation 15…Qxd7 in brackets, the buttons -->
<!-- screenshot: tui-chess-scid.png: the terminal app (Classic blue) with club.si4 open full screen in blocks: the filter buttons with their keys, the table of three games with Morphy's first under the cursor, the state line -->

The table fills from the index as it streams by, and a game's moves are read from the `.sg4`
(`.sg5`) file only when you open it, so a base of millions of games opens as quickly as a PGN file of
the same size. Each game shows on the board with its variations, comments, annotation glyphs
(`$1` … `$255`), null moves and its own start position when it has one, and its extra tags
(*Annotator*, *Opening*, *Source* and the rest) with its tags. A line of your own is saved
as a new PGN file ([Chess: playing on](chess-play.md)); the database is never changed.

A SCID 5 base also gives each game its *EventDate* tag from the index, and leaves out a game
SCID marked deleted (its *D* flag) but has not compacted away yet. Its `.sg5` file may be larger
than 4 GB (Lumbra's Gigabase of 12.3 million games is 4.2 GB), and the base's own description
in the names file is passed over. **What is not read:** in a SCID 4 base the
*deleted* mark (such a game still shows) and the event's date kept in the index; SCID's other
flags in either. The names file is read whole, up to 256 MB; one game up to 128 KB, as SCID
itself writes them.

## Finding games

The search store reads a PGN file as a line per game: the players, event, site, date, ECO code
with the opening's name, and result. So **Find** (**Ctrl+F**) finds a game by a player's name,
a tournament or an opening (`Philidor`, `Morphy Paris`). A hit opens that game: in the desktop
app on the board in the preview pane, in the terminal app full screen. A SCID or ChessBase
database is read from its `.si4`, `.si5` or `.cbh` file; the files beside it (`.sg4`, `.sn4`,
`.sg5`, `.sn5`, `.cbg`, `.cba`, `.cbp`, `.cbt` and ChessBase's others) are not read as text, so
they are no hits of their own.

**Find this position.** The store also keeps, for each game, the positions its main line
reaches (as Polyglot keys, 8 bytes each). On any chess board, a game's, an EPD position's or a
book's, *Find this position* among the buttons (**p**, also in **Shift+F10** and **F9**)
lists the games in your PGN files that reach it, under the game's parts: *Games that reach this
position: 12*, each as *classics.pgn · game 3*, with the players, result and date for games of
the file on view. While it looks, the line under the view says *Looking for the games…*. **Tab**
to the list, **↑** **↓** to a game and **Enter** (desktop app: a double-click too) opens it: a
game of this file on this board, a game of another file in that file's own view (desktop app: a
window of its own; terminal app: full screen). The list goes when the position changes. The start
position is left out (every game has it). At most 500 games are listed: of a position more games
reach, the first 500 the store took in, sorted by file, so a position of millions of games is
answered as quickly as a rare one. It needs *Words in files* on (*Settings → Search*); without
it the line under the view says so, and *No game in the search store reaches this position*
when none does.

*game 3* is the table's third row: the positions are read from the games as the table cuts the
file apart, by the same reader, so a comment left open or an `Event` tag with no game after it
counts the same in both. Earlier versions counted such files differently, so a hit after such a
game could open the game next to the right one. A store from before gets the positions of those
files made again, once: only the PGN files whose last numbered game comes before their last row
(the store tells this from what it keeps, without reading any file; a file whose last game has
no moves, or with more games than positions are kept for, is among them), and only their
positions: their text and vectors stay, and no other file is read. The pass goes on where it got
to when the app was closed, and a file on a disk that is not plugged in is made again once the
disk is back, by itself.

![The Opera Game at 2…d6 in the desktop app with Find this position pressed: Games that reach this position: 1, and below it classics.pgn · game 1 with Morphy, Paul – Duke Karl / Count Isouard 1-0 1858.11.02; Find this position beside Engine under the board](../screenshots/gui-chess-position.png)

<!-- screenshot: gui-chess-position.png: the Opera Game at 2…d6 in the desktop app's games window in blocks after Find this position: Games that reach this position: 1, and the list with classics.pgn · game 1 and Morphy, Paul – Duke Karl / Count Isouard 1-0 1858.11.02; Find this position among the buttons -->

A store made before this release reads every PGN file again once, for the positions: only
`.pgn`, `.pgn.gz` and `.pgn.zst` files, nothing else. SCID databases are found and their
positions kept the same way; a store made before Coxswain read them reads every `.si4` file once
again for them, and one made before it read SCID 5 every `.si5` file once (nothing else). Up to 100,000 games and 2,000,000
positions of each file are kept, read game by game. A PGN file is read for Find whatever its size
(*Largest file read (MB)*, `[search] text_max_size`, does not apply to it), but the store keeps
4 MB of lines of it: about the first 40,000 games of a big file, and of a packed file no more
than 1 GB unpacked.

**Every game of a large database.** A game file larger than those 4 MB (a PGN file, a SCID or
ChessBase database) is read for Find through its games table ([Large
databases](#large-databases)), which is kept, so the file is read once for both. Find then
looks through every game of it, millions too: a game whose players, event, site or opening hold
every word of the query, or whose year or ECO code is one of them (`Aronian 2014`, `Carlsen
Wijk`, `B90`), is a hit of its own, the words found lit in its line: *Aronian, Levon – Carlsen,
Magnus · Tata Steel · Wijk aan Zee · 2014.01.19 · B90 Sicilian Defense: Najdorf Variation · ½-½*.
The hits of one file stand where the file's own hit would, its first games in the file's
order, and the count above the group counts all of them. **Enter** (both apps) or a click
(desktop) opens that game on the board: in the preview pane in the desktop app, full screen in
the terminal app. Year and ECO code count only as words of their own; a word is found inside
a name (`aron` finds Aronian). A database in a folder Find does not read is not looked through,
nor one changed since its table was made, until the search helper has read it again.

**Ask** uses the same tables: a question that names a player is answered from a summary of
his or her games there, all of them ([A player in a game
database](../search/ask.md#how-much-it-reads)).

A store made before this release reads each game file over 4 MB once more, in the
background, to make its table: only those files, and nothing the store keeps of them is read or
made again (their text and their vectors stay). It runs after the new files of a scan are read,
and stops for the next scan after a minute, between files: a file it has begun is read to its
end, however long that takes.

## ChessBase databases

A ChessBase database is a `.cbh` file and the files beside it under the same name: `.cbg` holds
the moves, `.cbp` the players, `.cbt` the tournaments, `.cba` the annotations, and more for
ChessBase's own use. Put the cursor on the `.cbh` file: it opens as a PGN file does, with the
same keys in both apps (**Enter**, **Space** for the preview pane in the desktop app, **F3** or **Alt+K**,
*Open games* in **Shift+F10** and **F9**). The other files of the database are not opened on their
own.

![Morphy's Opera Game read from a ChessBase database, Classics.cbh, in the desktop app's chess window: the board at 15…Nxd7, the moves beside it with the variation 15…Qxd7 in brackets, Game 1 of 3](../screenshots/gui-chess-cbh.png)

![The terminal app's table of games of Classics.cbh: three games of the 1850s with players, result, date, event, ECO, opening and moves, the key line below](../screenshots/tui-chess-cbh.png)

<!-- screenshot: gui-chess-cbh.png: the Opera Game from Classics.cbh in the desktop app's games window in blocks at 15…Nxd7: the board, the heading, the moves, the move tree with the variation 15…Qxd7 in brackets, Game 1 of 3 on the line under it -->
<!-- screenshot: tui-chess-cbh.png: the terminal app (Classic blue) with Classics.cbh open full screen in blocks: the filter buttons, the table of three games of the 1850s with players, result, date, event, ECO, opening and moves, the state line -->

- **The table** comes from the `.cbh` file alone, a record of 46 bytes a game, so a database of
  millions of games fills it as quickly as a PGN file: the players as *Last, First*, their
  Elo, the result, the date, the tournament as the event, and the ECO code with its opening's
  name. **Moves** is the count ChessBase keeps (at most 255). Deleted games and ChessBase's
  guiding texts are left out, so **#** counts the games shown, not ChessBase's game numbers.
- **A game** is read from the `.cbg` file when it is opened, with its variations, and shown on
  the board as a PGN game is. Its moves are checked one by one: a game whose moves cannot be
  read to the end (a damaged file, a move that cannot be played) shows the moves read, and the
  comment above them says *The rest of this game could not be read from the ChessBase
  database.*
- **Annotations** from the `.cba` file come with the moves: texts before and after a move (in
  every language the game has, one after the other), symbols (`!`, `?!`, `±` …), coloured
  squares and arrows ([Arrows and coloured squares](#a-game-on-the-board)), the engine's
  evaluation as `[%eval 1.50,22]` (pawns, then the depth; `#3` a mate), also shown as the
  evaluation bar beside the board ([Analysing a whole game](chess-play.md#analysing-a-whole-game)), and the time spent as
  `[%emt 0:01:05]`. The game's own text goes before the first move. Training questions,
  pictures, sounds, videos and the rest are left out. A `.cba` record that is not the game's is
  left out whole and the moves show without it.
- **Set-up positions** are read: the game starts from its position, as a PGN game with a `FEN`
  tag does. An older database often stores a set-up position without the castling rights its
  moves use: such a right is added when the king and rook stand where it needs them, and the
  game says *The set-up position did not hold castling rights its moves use; they were added.*
- **Chess960 games** (Fischer Random) start from their own position, with the tag
  `Variant "Chess960"` and a `FEN` in Shredder-FEN (`HAha`), and castle as Chess960 does: the
  move list writes `O-O` and `O-O-O`, the board puts king and rook on their squares, and the
  engine is told the game is Chess960.
- **Databases past 4 GB** (a `.cbg` or `.cba` file that big) keep their games' places in a
  `.cbj` file beside them; it is read for those.
- **Archives** (`.cbv`, ChessBase's *backup* of a database in one file) open as the database
  they hold, with the same keys: the files its games need are unpacked once into Coxswain's
  own folder in the cache (`coxswain/cbv/` there, removed a day later; the last four archives
  are kept at a time, and one still open in the preview is never removed), and the archive is never changed. An archive
  holding several databases lists the games of all of them, one database after the other, in
  one table; pictures and other files in it are left. ChessBase backs up a PGN database as
  a `.cbv` too: such an archive holds a `.pgn` file, which is unpacked and opens as a PGN file
  does. An archive that says it unpacks to far more than its packed
  bytes could hold, to more than 16 GB, or to more than the disk has free (keeping 1 GB) is
  refused with a message before anything is written; the bar shows the unpacking, then the
  reading, and closing the preview stops both. Find reads a
  `.cbv` file as it does a `.cbh` one; every database in it, and an archived PGN file's games.
  A store made before coxswain 2.35.0 reads each `.cbv` file once more, so the games of an
  archive's other databases and of an archived PGN file are found too; no other file is read
  again. These readers are tried on real archives made by ChessBase every night
  (`crates/coxswain-core/tests/README.md`).
- **Find** reads a `.cbh` file as a line per game and keeps the positions of its games, as it
  does a PGN file's ([Finding games](#finding-games)). A store made before this release reads
  each `.cbh` file once, for the first time; no other file is read again.
- **Nothing is written** to the database. *Save as new PGN* (**s**) and *Save as
  annotated PGN* propose a new PGN file next to it ([Save as new PGN](chess-play.md#save-as-new-pgn)):
  `Mega line.pgn` for `Mega.cbh`.

Not read: ChessBase's newer `.2cbh` format (how it stores moves is not publicly known), its
password-protected archives (`.cbz`, a name comic books use too: unpack them in ChessBase), and
Chess960 games in ChessBase's second Chess960 encoding (they show the note, as a damaged game
does). Without the `.cbg` file every game shows the note and no moves;
without `.cbp` or `.cbt` the names are empty. Every file is read with care for damage: a
record's size and every name's number are checked before they are used, a game is read up to
16 MB, and up to 50,000 moves and 64 levels of variations.

## Files it reads

| Ending | What |
|---|---|
| `.pgn` | Games, in PGN: tags, moves in SAN, variations, comments in `{ }` and after `;`, NAGs (`$1` … `$255`), null moves (`--` or `Z0`, shown as `--`: the other side moves next), results. Files in Windows-1252 (old Latin-1 files) and files that start with a byte order mark are read too |
| `.pgn.gz`, `.pgn.zst` | The same, packed with gzip or Zstandard |
| `.si4` (with `.sg4`, `.sn4`) | A SCID 4 database: the same games, in SCID's files ([SCID databases](#scid-databases)) |
| `.si5` (with `.sg5`, `.sn5`) | A SCID 5 database: the same, in SCID 5's newer files ([SCID databases](#scid-databases)) |
| `.cbh` | A ChessBase database, with its `.cbg`, `.cbp` and `.cbt` files beside it, and its `.cba` (annotations) and `.cbj` (past 4 GB) when it has them ([ChessBase databases](#chessbase-databases)) |
| `.cbv` | A ChessBase archive: the database it holds ([ChessBase databases](#chessbase-databases)) |
| `.epd`, `.fen` | Positions, one a line |
| `.bin` | A Polyglot opening book (the format of Polyglot, the book tool, used by most chess programs): its moves for each position, read by a binary search |

Broken games are skipped or read as far as they go; nothing in a file can stop the app. A file
takes no more than the table can hold: the first 1,073,741,824 games (52 bytes each on the
disk), names that take 256 MB of memory while the file is read (32 bytes a different name:
about 8 million players, events and openings), and a packed file unpacked to no more than
64 GB. Past that, the line above the table adds *the first 1073741824 games only: the file has
more than Coxswain reads*. One game
is read up to 16 MB, a line up to 1 MB and a tag up to 4 KB.
Chess960 games with a `FEN` tag are read; SCID 4, SCID 5 and ChessBase databases and archives (`.cbv`) are.
ChessBase's password-protected archives (`.cbz`), its newer `.2cbh` format and other databases are not.

## Settings and config.toml

*Settings → Games*, in both apps:

| Setting | `config.toml` | Values |
|---|---|---|
| *Move notation* | `[chess] notation` | `figurines` (default), `letters` |
| *Chess board* | `[chess] board` | `theme` (default), `green`, `brown` |
| *Opening book* | `[chess] book` | A path to a Polyglot `.bin` book; empty (default): the first book next to the game file |
| *Game pieces in the terminal* | `[chess] pieces` | `auto` (default), `pictures`, `octants`, `sextants`, `quadrants`, `halves`, `figurines` ([Game pieces in the terminal](game-pieces.md#the-setting)) |
| *Position index for every games table* | `[chess] position_index` | `false` (default): a database gets a position index only when its table's *Build position index* is pressed; `true`: every games table opened builds one in the background |
| *Position index depth* | `[chess] position_depth` | `"15"` or `"30"` (default) moves of each game, or `"all"`: the whole game |

```toml
[chess]
notation = "letters"
board = "brown"
book = "~/chess/books/gm2600.bin"
```

*Notation* and *Flip* in the view change only what you see now; Settings sets what it starts with.

## Questions

#### What do the arrow keys do on a game?

The board has the focus when a game opens, and there **→** and **←** step through the game,
**↓** and **↑** go to the next and the previous variation of the move shown, and **Home** and
**End** go to its start and its end. **Tab** goes to the other parts (the moves, the move tree,
the buttons), where the arrows move in that part; **Shift+Tab** goes back.

<a id="why-do-i-see-the-variations-at-a-move-on-one-computer-and-not-on-another"></a>

#### Where are the variations?

All of them are in the move tree, each in brackets after the move it replaces, with the
comments. A click on a move there (desktop app), or **Enter** on its line (terminal app), goes to
it. Where the position on the board has more than one next move, *Variations* lists them: choose
one with **←** **→** and the moves go on with it.

#### Why do the arrow keys not move the cursor after I looked at a game?

In the desktop app's preview pane a click on the table or a game gives that game the keys: the
arrows move in the part with the focus. **Esc** on a game goes back to the table (as *Games*
does), and on the table gives the keys back to the panels (a click on a panel does too).

#### How do I go back from a game to the table?

**Esc**, or *Games* among the buttons (also in **Shift+F10** and **F9**). **Esc** on the table
closes the whole view. *Previous game* and *Next game* (**PgUp**, **PgDn**) go to the game before
or after without the table.

#### Can I play against an engine?

Yes, from any position: play your own moves on the board, and **a** (*Engine*) asks an
installed Stockfish for its best lines; **b** plays its best move. See [Chess: playing on and the
engine](chess-play.md).

#### Why does Find this position find no game?

It looks in the search store, which holds the positions of PGN files under the folders Find
reads, once they have been read (*Settings → Search* shows how far it is). Words in files must
be on. Positions are the main line's only, not variations', and of each file the first 100,000
games.

#### Does it read ChessBase files?

Yes, a ChessBase database (`.cbh`, with its `.cbg`, `.cbp` and `.cbt` files beside it): its
games, players, tournaments and moves with their variations, its annotations (texts, symbols,
evaluations, coloured squares and arrows on the board) and its Chess960 games, and its `.cbv`
archives as the database they hold, but not the newer `.2cbh` format or password-protected
`.cbz` archives ([ChessBase databases](#chessbase-databases)). Besides that: PGN (also packed as `.pgn.gz` or `.pgn.zst`), SCID databases (`.si4`, `.si5`), EPD, FEN and Polyglot books, Go
games in SGF ([Go games](go.md)), draughts games in PDN ([Draughts games](draughts.md)) , xiangqi
games in PGN and DhtmlXQ ([Xiangqi games](xiangqi.md)) , shogi games in KIF and CSA ([Shogi games](shogi.md)) and bridge deals in PBN ([Bridge deals](bridge.md)). For a `.2cbh` database or a password-protected `.cbz` archive, export the games to PGN in ChessBase.

#### Why does a ChessBase game end with a note?

Its moves could not be read to the end: the comment above them says *The rest of this game
could not be read from the ChessBase database.* The moves before that point are shown and
checked. It happens with a damaged `.cbg` file, a game stored with a move that cannot be
played (some imported online games have one), a Chess960 game in ChessBase's second Chess960
encoding, or when the `.cbg` file is missing. ChessBase itself may still show such a game; export it to PGN there to read it whole.

#### How do I open a SCID database?

Put the cursor on its `.si4` file (the index; the `.sg4` and `.sn4` files must sit beside it
under the same name), or for a SCID 5 database its `.si5` file (with `.sg5` and `.sn5`), and
press **Enter** or **Alt+K**, or **Space** for the preview in the desktop app and **F3** in the terminal app.
The table shows its games like a PGN file's.

#### Can I open a database inside a zip?

Yes. **Enter** on the zip opens it like a folder; on a games file inside (a `.pgn`, a ChessBase
`.cbv` archive or `.cbh` database, a SCID `.si4` or `.si5` index, an `.sgf` …) press **Enter**
in either app (the command line says *Enter: Open games*), **F3** in the terminal app, or rest
the cursor on it with the preview open in the desktop app. A PGN family file is read as the
archive unpacks it, and an opening book, an EPD or FEN file and a Go file up to 64 MB are
unpacked into memory: nothing is written to the disk. A ChessBase or SCID database (and a book
or Go file over 64 MB, or a locked file) is copied out into Coxswain's cache folder, a database
with the files beside it under its name (`.cbg`, `.cbp`, `.sg4` …), since its games are read in
pieces from those files, here and there. Either way its games table opens as outside the archive.
It works in an archive inside an archive too ([Archives as folders](../files/archives.md)).

#### What happens with a database too large to open inside its archive?

A games file over 256 MB in an archive (with the files of its database beside it: Lumbra's
Gigabase in SCID 5 is 4.9 GB in a 7z of 1.4 GB) is not copied into the cache. Opening it
instead asks *Unpack beside the archive*: *Lumbras.si5 is 4.9 GB: too large to open inside the
archive. Unpack it next to the archive, into …/LumbrasGigabase_OTB_si5, and open it there?*
**Enter** (or *Unpack and open* in the desktop app) copies the file and the files of its
database out into a folder beside the archive, named after it, as **F5** would: the status line
says how far it is, **Esc** (desktop: *Stop*) stops it, and **Ctrl+Z** undoes it. Then its games
open there, read like any other database ([Large databases](#large-databases)). **Esc** (or
*Cancel*) leaves it. The copy is yours, not the cache's: it stays until you delete it, and
the next time the same file opens there at once without asking. A folder of that name that
holds other files of those names is never written over: the next one, `… (2)`, is taken. Each
file is written under a passing name until it is whole. A 7z or a packed tar is unpacked once
for all the files, not once for each (a solid 7z unpacks from its start), and so is any copy
of several files of one folder of such an archive to a folder on the disk. It needs room for the whole database
beside the archive, and only an archive on the disk: one inside another archive is refused
as before.

#### Why does a SCID game show fewer moves than the table says?

The table's *Moves* come from the index; the board plays each move from the `.sg4` file. A move
that does not play (a damaged file) ends the game there, as a broken PGN game does.

#### Why does a game show arrows or coloured squares?

Its comments draw them: `[%cal Gb3f7]` is a green arrow from b3 to f7, `[%csl Rf7]` a red f7,
as ChessBase, Lichess and other programs write them, and as a ChessBase database's annotations
come in. They show with the move the comment follows and leave the comment's text; in the
terminal app the arrows are written under the board (`→ b3–f7`). A PGN file keeps them as
they are: Coxswain never changes it.

#### What happened to the numbers at the start of a ChessBase game's comment?

A run such as `[%evp 0,53,31,24,…]` is ChessBase's evaluation profile: the engine's score
of every ply, in hundredths of a pawn. Coxswain leaves it out of the comment in both apps and
does not draw it; the comment's own text stays. A position's `[%eval]` still shows on the bar
beside the board. The PGN file keeps it as it is.

#### Why does a ChessBase game say castling rights were added?

The game starts from a set-up position whose stored castling rights lack one that its moves use
(older databases stored none). The right is added when the king and the rook stand where it
needs them, so the game reads to its end, and the comment before the moves says so. Where they
do not stand there, the game stops at that castling, and the heading says so.

#### How do I see moves in my own language's letters?

*Settings → Games → Board → Move notation* → *Letters of the language*, or *Notation* among the
view's buttons (**n**, in **Shift+F10** and **F9** too). The
letters follow the app's language (*Settings → Looks → Language*).

#### Why does a game stop showing positions halfway?

A move in the file cannot be played from the position before it, usually a typing error, or
a null move (`--`) while in check. The heading names it; the moves after it are still listed in the
moves and the move tree, without a board.

### A large PGN file in an archive

A PGN file over 256 MB inside an archive (Lumbra's Gigabase in a 7z) opens with **Enter** (both
apps) or **F3** (terminal app) without a copy of it on the disk. The archive is unpacked once,
from its start, and the games go into the table as they come: the first rows show at once and
the line above the table says how far the reading is. A solid 7z cannot be unpacked from the
middle, so the table also keeps the text of each game, packed, in its folder in the cache
(`chess/tables/`): under a quarter of the PGN file's size, as games are packed in blocks of 256 KB (LZMA2),
the tags of a block's games next to each other, then their moves without the move numbers
(written back as they were when a game opens) (Lumbra's Gigabase: 12 GB of PGN, 2.7 GB in the cache with the table).
The blocks are packed hard (LZMA2 preset 6, tuned for text), which makes them about a tenth
smaller than a quicker packing would, at six times the work; so each block is packed on a thread
of its own, as many at once as the machine has cores (up to eight). The packed file is the same on
every machine, whatever its number of cores. Opening a game reads it from there,
in about 2 ms. Opened again with the archive unchanged, the table is taken as it is and
the archive is not read. Past 4 GB of tables in all the oldest go first, so a table as large as this one stays
only while it is the newest one (a table on screen keeps opening its games until its window closes, even when another window or app removes its folder meanwhile); an archive changed since is read again. **Measured** (Lumbra's Gigabase, a 2.5 GB 7z of one 12 GB PGN file, on a desktop with an SSD):
12,294,960 games, the first rows after 0.7 s, all read in 7 minutes on eight cores and 12 on four
(packing the games sets the pace; with two cores it takes about two and a half times as long as
on four), 134 MB of memory at most, opened again in 10 ms.

A PGN file in a **locked 7z** asks for the password first, the box the other locked archives
use ([Archive passwords](../files/archive-passwords.md)): **Enter** (or **F3**) on it, or the
preview, shows *Locked archive* and the box; once the password is given the games are read as they
unpack. A wrong password ends the reading with the same box again, and no table is kept.
A locked zip's large PGN file is still copied out, as before.

A PGN file inside another archive, in a split one or a
`.pgn.gz`, and a file of 256 MB or less, are copied out as before. **Esc** closes the
games window (terminal app: the view) and stops the reading.

#### What if the 7z with a big PGN file is locked?

You are asked for its password, as for any locked archive (desktop app: the preview's *Unlock*
link, or the box that opens when the table finds the archive locked; terminal app: the box that
opens on **Enter** or **F3**). With the right one the games are read as the archive unpacks. With a
wrong one the table stops with the box again and keeps nothing. The password is kept in memory for
this run only.

#### How fast is a big file?

The table fills as the file is read, at a few hundred MB a second: a million games show in a few
seconds, and you can filter and open games before it is done. Filtering and sorting a million
games takes a fraction of a second. Opened a second time, a file opens at once from the table
kept on the disk ([Large databases](#large-databases)).

The work is shared by the processor's cores in both apps on every system. The terminal app's
static Linux build and both apps on OpenBSD take their memory from mimalloc, as the system's
own allocator there holds threads back: musl's lets only one thread at a time take memory, and
OpenBSD's makes them wait on its locks.

#### Can I open a big PGN file inside a 7z without unpacking it?

Yes, one over 256 MB too: press **Enter** on it (**F3** in the terminal app). It is read as the
7z unpacks and its games fill the table; nothing is unpacked to your disk, but the table keeps each
game's text, packed, in the cache (under a quarter of the PGN file's size), because a solid 7z cannot
give a game from its middle. See [A large PGN file in an archive](#a-large-pgn-file-in-an-archive).
Close the games window and the reading stops; the table is kept for 30 days (while it is the newest, if it is over 4 GB), **Clear** on the
*chess/* row of Disk use removes it.

#### Why does reading a huge PGN in an archive take longer on a two-core machine?

Its games' text is packed hard, so it takes a tenth less room in the cache, and that packing is
six times the work of a quicker one. With four cores or more the work is shared and the reading is
faster than with the quicker packing; with two it is about 2.3 times slower. It happens once, the
first time the file is read, in the background: you can filter and open games while it runs. The
packed file is the same on every machine, so a table is never made again because the machine
changed, and a table already kept, packed the quicker way, is taken as it is and not read again.

#### Can it open a database of millions of games?

Yes, of any size, in the same memory: the table of games is kept on the disk, not in memory
([Large databases](#large-databases)). The first opening reads the file once while the table
fills; the next one, of the same file unchanged, shows the table at once.

#### Why does Find show many games of one file?

A large game database is looked through game by game ([Finding games](#finding-games)): each
game with every word of the query is a hit of its own, so `Aronian` lists his games, not the
file once. The group shows the first few, in the file's order; the count above it, and *more*
(**Tab** in *All*), have the rest.

#### Why is my cache folder bigger after I opened a large database?

Its table of games is kept there (`chess/tables/`), 52 bytes a game and the names: 727 MB for
12.3 million games. It goes by itself 30 days after you last opened the file, when the file changes
or goes, or past 4 GB of tables in all; **Clear** on the *chess/* row of Disk use removes them
at once. A [position index](chess-positions.md#room-on-the-disk) (`positions/`) is kept apart and is
not counted in the 4 GB.

#### Why does the book line not show?

Coxswain found no book: *Settings → Games → Opening book* is empty or names a file that is
no Polyglot book, and the game file's folder has no `.bin` book. Name the book there, or put
it next to your PGN files.

#### Can I use more than one book?

One at a time: the one in Settings, else the first one in the game file's folder by name. To
see another, open it on its own (**Alt+K** on the `.bin` file), or name it in Settings.

#### Where does the opening name come from?

From the game's own `Opening` tag when it has one; else from lichess's table of openings (CC0),
by the game's first moves; else by its ECO code.

---
[← Previous: Build provenance](provenance.md) · [Next: Game pieces in the terminal →](game-pieces.md)
