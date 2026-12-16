//! The whole move tree as a `text` block: every variation and comment inline, as the file has
//! them, with NAG glyphs and the review's marks; each move a `link` span whose `follow` goes to
//! it, the move shown in the `match` role. The timeline stays for stepping through the line.

use std::ops::Range;

use super::{Games, Shown};
use crate::chess;
use crate::chess::pgn::Token;
use crate::preview::{Arena, Count, Error, Marks, Next, Role, Span, Target, Text};

/// The block's id.
pub(super) const TREE_TEXT: u32 = 17;

/// The pieces a line holds before it goes on on the next, at a move of White's: a book wraps
/// a long game so, and an app that cuts a long line (the desktop app at 2,000 spans) loses no
/// move. A piece is at most four spans.
const LINE_PIECES: usize = 120;

/// One piece of a line of the move tree.
enum Piece {
    Move { node: u32, number: Option<String> },
    Comment(String),
    Open,
    Close,
    Result(String),
}

/// The move tree laid out in lines, made again when the game's tree grows.
#[derive(Default)]
pub(super) struct MoveText {
    lines: Vec<Vec<Piece>>,
    /// The tree's nodes when it was laid out.
    nodes: usize,
    /// A new one at each change to what the lines show (a move played, another move shown, the
    /// notation): the app takes the lines again.
    pub(super) rev: u32,
}

impl MoveText {
    pub(super) fn count(&self) -> Count {
        Count::Exact(self.lines.len() as u64)
    }

    /// Lays the tree out again when it has nodes it had not, and takes a new revision.
    pub(super) fn sync(&mut self, s: Option<&Shown>) {
        self.rev = self.rev.wrapping_add(1);
        let Some(tree) = s.and_then(|s| s.game.tree()) else {
            self.lines.clear();
            self.nodes = 0;
            return;
        };
        if tree.nodes.len() == self.nodes && !self.lines.is_empty() {
            return;
        }
        self.nodes = tree.nodes.len();
        self.lines.clear();
        let mut line = vec![];
        // How deep in brackets the layout is: the main line 0, its variations 1.
        let mut depth = 0;
        for t in tree.layout() {
            if let Token::Move { number: Some(_), .. } = &t
                && depth <= 1
                && line.len() >= LINE_PIECES
            {
                self.lines.push(std::mem::take(&mut line));
            }
            match &t {
                Token::Open { depth: d } => depth = *d,
                Token::Close { depth: d } => depth = d.saturating_sub(1),
                _ => {}
            }
            match t {
                // A variation of the main line on lines of its own; deeper ones inline.
                Token::Open { depth: 1 } => {
                    if !line.is_empty() {
                        self.lines.push(std::mem::take(&mut line));
                    }
                    line.push(Piece::Open);
                }
                Token::Close { depth: 1 } => {
                    line.push(Piece::Close);
                    self.lines.push(std::mem::take(&mut line));
                }
                Token::Open { .. } => line.push(Piece::Open),
                Token::Close { .. } => line.push(Piece::Close),
                Token::Move { node, number } => line.push(Piece::Move { node, number }),
                Token::Comment { text } => line.push(Piece::Comment(text)),
                Token::Result { text } => line.push(Piece::Result(text)),
            }
        }
        if !line.is_empty() {
            self.lines.push(line);
        }
    }

    /// Another game shown, or your line dropped: laid out again at the next sync, whatever
    /// its count of moves.
    pub(super) fn clear(&mut self) {
        self.lines.clear();
        self.nodes = 0;
    }

    pub(super) fn range(&self, want: Range<u64>) -> Range<u64> {
        let end = want.end.min(self.lines.len() as u64);
        want.start.min(end)..end
    }
}

impl Games {
    /// Writes lines `range` of the move tree.
    pub(super) fn tree_chunk<'s>(&'s self, out: &mut Arena<'s>, range: Range<u64>) {
        let Some(s) = &self.shown else { return };
        let Some(tree) = s.game.tree() else { return };
        let v = s.game.view();
        let at = v.step.checked_sub(1).and_then(|i| v.line.get(i as usize)).copied();
        let review = self.side.review();
        for i in range {
            let Some(line) = self.moves.lines.get(i as usize) else { break };
            let start = out.spans.len() as u32;
            // A space between pieces, none after an opening bracket.
            let gap = |out: &mut Arena<'s>| {
                if out.spans.len() as u32 > start && out.spans.last().is_none_or(|s| out.str(&s.text) != "(") {
                    out.spans.push(Span { text: Text::Borrowed(" "), ..Span::default() });
                }
            };
            for p in line {
                match p {
                    Piece::Move { node, number } => {
                        let Some(n) = tree.nodes.get(*node as usize) else { continue };
                        gap(out);
                        if let Some(num) = number {
                            out.spans.push(Span { text: Text::Borrowed(num.as_str()), role: Role::Dim, link: None });
                        }
                        let (glued, apart) = chess::nags(&n.nags);
                        // The review's mark, where the file gives no mark of its own.
                        let marked = review.and_then(|r| r.plies.iter().find(|p| p.node == *node)).and_then(|p| p.mark).filter(|_| glued.is_empty());
                        let mark = marked.map(chess::nag).unwrap_or_default();
                        let text = out.make(format_args!("{}{glued}{mark}", chess::show_san(&n.san, &self.pieces)));
                        let link = out.make(format_args!("n:{node}"));
                        let role = if Some(*node) == at { Role::Match } else { Role::Link };
                        // Pickable too, so the terminal app's Enter reaches any move of a line.
                        out.marks.push((Target::Span(i, out.spans.len() as u32 - start), Marks::PICKABLE));
                        out.spans.push(Span { text, role, link: Some(link) });
                        if !apart.is_empty() {
                            let t = out.make(format_args!(" {apart}"));
                            out.spans.push(Span { text: t, role: Role::Dim, link: None });
                        }
                    }
                    Piece::Comment(c) => {
                        gap(out);
                        out.spans.push(Span { text: Text::Borrowed(c.as_str()), role: Role::Comment, link: None });
                    }
                    Piece::Open => {
                        gap(out);
                        out.spans.push(Span { text: Text::Borrowed("("), role: Role::Dim, link: None });
                    }
                    Piece::Close => out.spans.push(Span { text: Text::Borrowed(")"), role: Role::Dim, link: None }),
                    Piece::Result(r) => {
                        gap(out);
                        out.spans.push(Span { text: Text::Borrowed(r.as_str()), role: Role::Strong, link: None });
                    }
                }
            }
            out.lines.push(start..out.spans.len() as u32);
        }
    }

    /// A move of the tree picked (`Target::Span`, the terminal app's Enter on a line): its link
    /// followed, as a click follows it.
    pub(super) fn pick_span(&mut self, row: u64, span: u32) -> Result<Next, Error> {
        let mut a = Arena::default();
        self.tree_chunk(&mut a, row..row.saturating_add(1));
        let link = a.lines.first().and_then(|l| a.spans.get((l.start + span) as usize).filter(|_| span < l.end - l.start)).and_then(|s| s.link.as_ref()).map(|l| a.str(l).to_string());
        match link {
            Some(link) => self.follow(&link),
            None => Ok(Next::Same),
        }
    }

    /// A move of the tree followed (`n:12`): the board goes to it, through the variations on
    /// its way.
    pub(super) fn follow(&mut self, target: &str) -> Result<Next, Error> {
        let Some(node) = target.strip_prefix("n:").and_then(|n| n.parse::<u32>().ok()) else { return Ok(Next::Same) };
        let Some(s) = &mut self.shown else { return Ok(Next::Same) };
        let Some(tree) = s.game.tree() else { return Ok(Next::Same) };
        let mut path = vec![];
        let mut at = Some(node).filter(|&n| (n as usize) < tree.nodes.len());
        while let Some(n) = at {
            path.push(n);
            at = tree.nodes[n as usize].parent;
        }
        if path.is_empty() {
            return Ok(Next::Same);
        }
        path.reverse();
        s.game.apply(bragd_boards::Event::First);
        for n in path {
            let v = s.game.view();
            let e = match v.branches.iter().position(|&b| b == n) {
                Some(i) => bragd_boards::Event::Branch(i as u32),
                None if v.line.get(v.step as usize) == Some(&n) => bragd_boards::Event::Step(1),
                None => break,
            };
            s.game.apply(e);
        }
        self.follow_line();
        self.position_changed();
        Ok(Next::View)
    }
}
