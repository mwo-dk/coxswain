//! A xiangqi game's opening tree played from, as before: bragd-boards shows xiangqi but plays no
//! xiangqi move yet (bragd#595), so a tree move that is not the game's own next one starts "your
//! line" here, by Coxswain's own xiangqi moves (`positions::play_tree_move`): the board shows the
//! position after it, the tree goes on from there, and Left and Right step through the line.

use super::{Games, Next};
use crate::chess::play::Played;
use crate::chess::{Format, positions};

/// Your line of tree moves, played on from the game's position shown.
pub(super) struct Line {
    pub(super) moves: Vec<Played>,
    /// Moves of it shown: 0 is the game's position it starts from.
    pub(super) at: usize,
    /// The position after move `at`, as a board.
    pub(super) board: bragd_boards::Game,
}

/// The board of a position of your line, turned as the game's is (Flip).
fn board(fen: &str, flipped: bool) -> bragd_boards::Game {
    let text = format!("[Game \"Chinese Chess\"]\n[SetUp \"1\"]\n[FEN \"{fen}\"]\n\n*\n");
    let mut g = bragd_boards::Game::open(Format::Xiangqi, text.as_bytes());
    if flipped {
        g.apply(bragd_boards::Event::Flip);
    }
    g
}

impl Games {
    /// The position your line shows, when one is played and stepped into.
    pub(super) fn line_fen(&self) -> Option<&str> {
        let l = self.xline.as_ref()?;
        l.at.checked_sub(1).map(|i| l.moves[i].fen.as_str())
    }

    /// The board of your line, instead of the game's.
    pub(super) fn line_board(&self) -> Option<&bragd_boards::View> {
        self.xline.as_ref().filter(|l| l.at > 0).map(|l| l.board.view())
    }

    /// A xiangqi tree move picked: the game's own next move is stepped to; any other starts or
    /// goes on with your line, cut after the move shown.
    pub(super) fn xiangqi_tree_move(&mut self, uci: &str) -> Next {
        let Some(fen) = self.position().map(|p| p.into_owned()) else { return Next::Same };
        let last = match self.xline.as_ref().filter(|l| l.at > 0) {
            Some(l) => Some((l.moves[l.at - 1].white, l.moves[l.at - 1].number)),
            None => self.shown.as_ref().and_then(|s| {
                let v = s.game.view();
                let n = *v.line.get(v.step.checked_sub(1)? as usize)?;
                let node = s.game.tree()?.nodes.get(n as usize)?;
                Some((node.white, node.number))
            }),
        };
        let Some(m) = positions::play_tree_move(Format::Xiangqi, &fen, uci, last) else { return Next::Same };
        // The game's own move from here: stepped to, as a move of the game.
        if self.xline.as_ref().is_none_or(|l| l.at == 0)
            && let Some(s) = &mut self.shown
            && let Some(tree) = s.game.tree()
        {
            let v = s.game.view();
            let here = v.step.checked_sub(1).and_then(|i| v.line.get(i as usize)).copied();
            let next: Vec<u32> = match here {
                Some(n) => tree.nodes.get(n as usize).map(|n| n.children.clone()).unwrap_or_default(),
                None => tree.roots.clone(),
            };
            if let Some(&n) = next.iter().find(|&&n| tree.nodes.get(n as usize).and_then(|n| n.fen.as_deref()) == Some(m.fen.as_str())) {
                let e = match v.branches.iter().position(|&b| b == n) {
                    Some(i) => bragd_boards::Event::Branch(i as u32),
                    None => bragd_boards::Event::Step(1),
                };
                return self.board(e);
            }
        }
        let b = board(&m.fen, self.flipped);
        match &mut self.xline {
            Some(l) => {
                l.moves.truncate(l.at);
                l.moves.push(m);
                l.at = l.moves.len();
                l.board = b;
            }
            None => self.xline = Some(Line { moves: vec![m], at: 1, board: b }),
        }
        self.line_moved();
        Next::View
    }

    /// Left and Right in your line; Left on its first move goes back to the game, and Left
    /// at the game's position it starts from steps the game back, as before.
    pub(super) fn line_step(&mut self, by: i64) -> Next {
        let Some(l) = &mut self.xline else { return Next::Same };
        let to = (l.at as i64).saturating_add(by).clamp(0, l.moves.len() as i64) as usize;
        if to == l.at {
            return if by < 0 { self.board(bragd_boards::Event::Step(-1)) } else { Next::Same };
        }
        l.at = to;
        if to > 0 {
            l.board = board(&l.moves[to - 1].fen, self.flipped);
        }
        self.line_moved();
        Next::View
    }

    /// Your line shown moved: the tree of its position.
    fn line_moved(&mut self) {
        self.refresh_tree();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_board_from_a_xiangqi_fen() {
        let fen = "rnbakabnr/9/1c5c1/p1p1p1p1p/9/9/P1P1P1P1P/1C2C4/9/RNBAKABNR b - - 1 1";
        let b = board(fen, false);
        let v = b.view();
        assert_eq!((v.columns, v.rows), (9, 10));
        // The cannon moved to the centre file: e, third row from the bottom.
        let at = |c: usize, r: usize| v.cells[r * 9 + c].piece;
        assert_eq!((at(4, 7), at(1, 7)), (Some("xiangqi:rC"), Some("xiangqi:rC")));
        assert_eq!(at(7, 7), None);
    }
}
