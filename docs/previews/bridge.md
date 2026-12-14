[← README](../../README.md) · [Docs index](../README.md) · [The preview pane](README.md)

# Bridge deals

A **PBN** file (Portable Bridge Notation) holds bridge deals: the four hands, who dealt and who
is vulnerable, the auction, the contract, the play card by card and the result. Coxswain shows
its deals in the same **table** as [chess games](chess.md), with the pairs, the contract and the
result, and each deal as **four hands round a table** with its auction, stepped through **trick
by trick**: the cards of each trick go from the hands to the middle of the table, and the
tricks won are counted for each side. Both apps have it. Coxswain only reads: it does not play,
deal or score.

![A bridge deal in the desktop app's window (Alt+K): North, West, East and South round the table with the cards each still holds, the fifth trick in the middle, beside it the pairs and the result 1NT S −1, the tricks one per line, and under the table the contract, dealer, vulnerability, tricks won and the auction in four columns](../screenshots/gui-bridge.png)

<!-- screenshot: gui-bridge.png: a bridge deal in the desktop app's games window in blocks (Cyber): North, West, East and South round the table with the cards each still holds, the fifth trick in the middle; beside it the tags, Contract 1NT by S · Dealer S · Vulnerable None and the tricks won, the auction in a grid of West, North, East and South, the tricks, the buttons -->

![The terminal app's bridge view in Classic blue: the four hands round the table in text, hearts and diamonds in red, the trick between West and East, the contract, the tricks won and the auction below, the tricks listed beside it](../screenshots/tui-bridge.png)

<!-- screenshot: tui-bridge.png: the terminal app (Classic blue) with the same deal full screen in blocks: the four hands round the table in text, the trick in the middle, the tags, the contract and tricks won, the auction grid, the tricks, the buttons with their keys -->

- [Using it](#using-it)
- [The table of deals](#the-table-of-deals)
- [A deal at the table](#a-deal-at-the-table)
- [Finding deals](#finding-deals)
- [Files it reads](#files-it-reads)
- [Questions](#questions)

## Using it

**Desktop app.** Put the cursor on a `.pbn` file and the preview pane (**Space**) shows its
table of deals. **Enter**, a double-click, **⤢** at the top right, **Alt+K** or *Open games* in the action menu
(**Shift+F10**) and the command list (**F9**) open it in a window of its own; **Esc** closes
that window.

**Terminal app.** **Enter**, **F3** or **Alt+K** on the file opens it full screen; so does *Open games* in
the action menu (**Shift+F10**) and **F9**. **Esc** closes it.

It is the same action as for chess and the other games: while the cursor is on it the command line (the status bar in the desktop app) says *Enter: Open games*, and the first few times the cursor rests
on a PBN file, the status line says *Alt+K opens its games: a table, then a board with every
move*. **F1** → *Features* → *Bridge deals* has the questions below; **F1** while a games file is open lists its keys and
buttons under *This preview*.

## The table of deals

| Column | What it shows |
|---|---|
| **#** | The deal's place in the file |
| **North–South**, **East–West** | The pairs, from the `North`, `South`, `East` and `West` tags |
| **Result** | The contract, its declarer and the tricks over or under it: `4♥ S =`, `3NT N +1`, `2♠× E −2`; `Pass` for a deal passed out |
| **Date**, **Event** | From the `Date` and `Event` tags |
| **Contract** | The contract and its declarer: `3NT S` |
| **Tricks** | How many tricks the file's play has |

**Filtering.** The same in both apps: **/** filters by player (in either pair); the buttons above
the table ask for *Contract* (**o**: `3NT`, `4♥`, or a declarer), *Years* (**y**) and *Rating at
least* (**e**), and *Clear filters* (**c**) clears them. There is no result choice: a deal's
result is its contract and tricks, which *Contract* and the table's order find.

**Sorting.** Desktop: a click on a heading sorts by it, a second click reverses. Both apps: **S**
on the table sorts by the next column, again the other way.

**Opening a deal.** **Enter** on its row (desktop app: a double-click too); in the window
(**Alt+K**) the table has the keys at once, in the preview pane click it first (**Esc** there
gives the keys back to the panels).

## A deal at the table

North is at the top, South at the bottom, West and East beside, each seat named with its player
(*North Ben*). Each hand shows the cards it still holds, suit by suit (♠ ♥ ♦ ♣), high to low,
`–` for a suit it has none of. In the middle: the cards of the trick you are on, each with the
seat that played it (*West ♣5 · North ♣2 · East ♣A · South ♣9*). The seat to lead next is
marked.

Beside the table: the deal's tags; a note with the contract, the dealer and the vulnerability
(*Contract 1NT by S · Dealer S · Vulnerable None*) and the tricks won (*Tricks: North–South 3 ·
East–West 2*); the auction as a grid of four columns, West, North, East and South, as bridge
players write it, the seats before the first call empty (`AP` is all pass); the tricks, a step a
trick, the cards in the order they were played; the buttons. The view's title says *Board 1*,
and the line under the view which deal of how many, *Game 3 of 24*.

The view's parts take the keys of [Previews in blocks](blocks.md#keys), the same in both apps;
**Tab** goes from part to part:

| Part or button | Keys | What it does |
|---|---|---|
| The tricks | **→** / **←**, **Home** / **End** | The next / previous trick, the deal before the first card / after the last trick (desktop app: **⏮ ◀ ▶ ⏭** too) |
| *Previous game*, *Next game* | **PgUp**, **PgDn** (while the board or the buttons have the focus) | The previous / next deal of the table |
| *Games* | **Esc** | Back to the table of deals |
| **Esc** | | On a game: back to the table, as *Games*; on the table: closes the view (desktop app: in the preview pane, the keys back to the panels) |

Each button is in the action menu (**Shift+F10**), the command list (**F9**) and F1's *This
preview* too.

**Who wins a trick.** From the cards played and the contract's trumps: the highest trump, else
the highest card of the suit led. The next trick is led from that seat, and its cards are read
from the file's columns in that order. A missing card (`-`) is left out.

## Finding deals

The search store reads a PBN file as a line per deal: the pairs, event, place, date, contract
and result. So **Find** (**Ctrl+F**) finds a deal by a player's name or a club's event, and a
hit opens that deal. A store made before this release reads every `.pbn` file again once, for
this: only `.pbn` files, nothing else is read again.

## Files it reads

| Ending | What |
|---|---|
| `.pbn` | PBN, as dealing and scoring programs write it: tags, `Deal` (the first seat, then the hands clockwise, `-` for one not known), `Auction` with its calls (`1C`, `2NT`, `Pass`, `X`, `XX`, `AP`, notes `=1=` skipped), `Play` with a trick per line in seat order, `Contract`, `Declarer`, `Result`; comments in `{}`; `%` lines. A tag whose value is `#` takes the deal before's, as PBN says. Text in UTF-8, else Windows-1252 |

Files are read as they stream by, a deal at a time; a deal ends at an empty line. What cannot
be read is skipped; nothing in a file can stop the app: a deal is read up to 16 MB, its auction
up to 320 calls, its play up to 13 tricks.

## Questions

#### Which files does it read?

PBN files (`.pbn`): deals with their hands, auction, play and result, as scoring programs and
dealers write them. Tags written `#` take the deal before's.

#### How is the winner of a trick found?

From the cards played and the contract's trumps: the highest trump, else the highest card of
the suit led; the next trick starts from that seat.

#### Why does a deal show no tricks?

The file has no `Play` section: many scoring files keep only the hands, the contract and the
result. The table and the auction still show.

#### Can it score a session or a hand?

No: it shows the result the file gives, as the contract and the tricks over or under it.

---
[← Previous: Shogi games](shogi.md) · [Next: Neural network models →](neural-networks.md)
