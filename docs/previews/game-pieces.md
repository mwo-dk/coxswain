[← README](../../README.md) · [Docs index](../README.md) · [The preview pane](README.md)

# Game pieces in the terminal

The terminal app draws the stones of a [Go game](go.md) from **block characters**: each stone is
the desktop app's own picture, drawn in dots, two dots across a character cell and up to four
down, on points as large as the window has room for. Where the terminal shows pictures, the
stones are the desktop app's own pictures ([below](#pictures-where-the-terminal-shows-them)). On
a small window the board falls back to characters on the lines, ● and ◉.

Chess, draughts, shogi and xiangqi games are drawn by the games preview in blocks, the same in
both apps ([Previews in blocks](blocks.md)): there the terminal app writes each piece as a
character on its square (chess figurines, draughts ⛀ ⛂ ⛁ ⛃), and this setting does not apply to
them ([Chess games](chess.md#notation-and-the-board)).

![The terminal app's game view in Classic blue: Morphy's Opera Game on a board of blue squares, each piece drawn in sextants, white pieces with a dark outline, black pieces solid, the yellow squares of the last move, the moves beside it](../screenshots/tui-game-pieces.png)

<!-- screenshot: tui-game-pieces.png: the terminal app (Classic blue) with a Go game, its stones drawn in sextants on the board's lines, the last stone with a red dot, the moves beside it -->

- [How it looks](#how-it-looks)
- [Pictures, where the terminal shows them](#pictures-where-the-terminal-shows-them)
- [The block characters](#the-block-characters)
- [The setting](#the-setting)
- [Questions](#questions)

## How it looks

A stone is drawn in the tones of its picture and the board's colour around it. Each character
cell has two colours only, the terminal's foreground and background: where a cell holds the
light and the dark of a stone and some of the board, the fewest dots take the colour of the next
fewest. The finer the block characters, the fewer such cells.

<a id="go-shogi-and-xiangqi"></a>

| Game | Drawn as | Needs |
|---|---|---|
| Go | Black and white discs on the lines, the last stone played with a red dot | Points of 3 rows and 7 columns: a 9 × 9 board in about 34 rows and 120 columns, 19 × 19 in about 64 rows and 200 |

A point of a board of lines has an odd number of rows and columns, so that the lines run through
the middle of a cell, as the box characters draw them. On a smaller window, or with *Figurines*
chosen, the board is the characters on the lines as before: ● and ◉.

## Pictures, where the terminal shows them

Where the terminal can show pictures, the terminal app's Go board draws the desktop app's own
stones, the same drawings, on its points; a picture carries its point's lines, so they meet the
lines around it. It asks the terminal once, the first time a board opens, and waits a second at
most for the answer:

| Terminal | Pictures by |
|---|---|
| kitty, Ghostty | kitty's graphics protocol |
| foot, WezTerm, xterm with sixel, mlterm, Konsole | sixel |
| Windows Terminal 1.22 and later | sixel, asked through the console when `WT_SESSION` says it is Windows Terminal |
| inside tmux | kitty's protocol, when the terminal outside is kitty or Ghostty and `allow-passthrough` is on in tmux (`set -g allow-passthrough on`); Coxswain does not turn it on |
| the Linux console, Windows' own console (conhost, without Windows Terminal), anything else | none: the stones are drawn from block characters, as below |

A point gets a picture when the board is large enough for points of three rows; a small window
keeps the characters. A picture goes with its stone when you step on or close the view. With
**pictures** chosen and a terminal that shows none, the line above the keys says *This terminal
shows no pictures: the pieces are drawn from block characters.* On Windows only Windows Terminal
is asked; an older Windows Terminal answers that it has no sixel, and the board keeps block
characters.

*As fine as the terminal draws* (`auto`, the default) and *Pictures, where the terminal shows
them* (`pictures`) draw pictures where the terminal shows them, block characters elsewhere;
the block-character choices and *Figurines* never draw pictures.

![The terminal app's game view in foot: the desktop app's chess pieces as sixel pictures on the board's blue squares, the moves beside it](../screenshots/tui-chess-pictures.png)

<!-- screenshot: tui-chess-pictures.png: the terminal app in foot with a Go game, its stones the desktop app's pictures in sixel on the board's lines, the moves beside it -->

## The block characters

| Choice | Characters | Dots in a cell | Needs |
|---|---|---|---|
| *Octants* | Unicode 16's octants (U+1CD00 …) | 2 × 4 | A terminal that draws them itself: kitty, Ghostty, foot |
| *Sextants* | Sextants (U+1FB00 …) | 2 × 3 | A terminal that draws them, or a font that has them |
| *Quadrants* | ▖ ▗ ▘ ▝ ▙ ▛ ▜ ▟ ▚ ▞ | 2 × 2 | Nearly every monospace font |
| *Half blocks* | ▀ ▄ | 1 × 2 | Every terminal, the Linux console too |
| *Figurines* | ● ◉ on the lines | | Any font |

*As fine as the terminal draws* (the default) draws pictures where the terminal shows them
(above); elsewhere it picks block characters by the terminal: octants in kitty, Ghostty
and foot, sextants in WezTerm, Alacritty and Konsole, half blocks on the Linux console and in
a VT terminal, quadrants everywhere else (inside tmux and screen too, which hide the terminal
outside). It reads `TERM` and `TERM_PROGRAM`, nothing else.

## The setting

*Settings → Games → Board → Game pieces in the terminal*, in both apps (the desktop app keeps it
for the terminal app). It sets how the terminal app draws Go stones:

| Setting | `config.toml` | Values |
|---|---|---|
| *Game pieces in the terminal* | `[chess] pieces` | `auto` (default), `pictures`, `octants`, `sextants`, `quadrants`, `halves`, `figurines` |

```toml
[chess]
pieces = "sextants"
```

## Questions

#### Why are the chess pieces not drawn from block characters any more?

Chess, draughts, shogi and xiangqi games are now shown by the games preview in blocks, which is
the same in both apps ([Previews in blocks](blocks.md)). Its board in the terminal app writes each
piece as a character on its square: chess figurines, draughts ⛀ ⛂ ⛁ ⛃. Go games keep their own
view, and this page's setting, for now.

#### Why does the terminal board show no pictures?

The terminal did not say it shows them: it is not one of kitty, Ghostty, foot, WezTerm, xterm
with sixel, mlterm, Konsole or Windows Terminal 1.22 or later, or it runs inside tmux without
`allow-passthrough`, or on Windows in the console without Windows Terminal. The stones are drawn
from block characters then. A small window gives points too small for pictures too: make it
larger, and the board takes pictures again.

#### Does Windows Terminal show the pictures?

Yes, from version 1.22, which draws sixel. Coxswain asks it the first time a board opens,
through the console's own input, and waits a second at most. In Windows' own console window
(conhost) and in older versions of Windows Terminal the stones are drawn from block
characters.

#### The stones show as boxes or gaps.

The terminal's font lacks those block characters, and the terminal does not draw them itself.
Choose *Quadrants* or *Half blocks* in *Settings → Games → Board → Game pieces in the terminal*
(`[chess] pieces = "quadrants"`): nearly every font has them.

#### Why are the Go stones only characters?

The window is too small for points of three rows: a 19 × 19 Go board needs about 64 rows
([How it looks](#how-it-looks)). A smaller terminal font gives more rows. *Figurines* keeps the
characters on purpose.

#### Which block characters does it use?

With *As fine as the terminal draws*, where the terminal shows no pictures: octants in kitty,
Ghostty and foot, sextants in WezTerm,
Alacritty and Konsole, half blocks on the Linux console, quadrants elsewhere. The table under
[The block characters](#the-block-characters) has them all; Settings chooses one by hand.

#### Why do the stones look rough at the edges?

A cell has two colours, and a stone is a few dozen dots: a point of 3 rows and 7 columns in
sextants is 14 × 9 dots. A larger window gives larger points and finer stones; octants are the
finest.

---
[← Previous: Chess games](chess.md) · [Next: Chess: playing on and the engine →](chess-play.md)
