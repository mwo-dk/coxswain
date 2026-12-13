//! One PGN game read in full: its tags, and its moves as a tree (the main line and every
//! variation), each move played on a board so that every position can be shown. The reader is
//! bragd-gamefiles' (`bragd_gamefiles::chess::pgn`), its boards rules-chess's; playing on and
//! the engines take cozy-chess boards (`play`), made from the same FEN.

pub use bragd_gamefiles::chess::pgn::*;

/// The moves of `g` from the first to `node`, in order; empty for none (the start position).
pub fn path_to(g: &Game, node: Option<u32>) -> Vec<u32> {
    let mut v = vec![];
    let mut at = node.filter(|&n| (n as usize) < g.nodes.len());
    while let Some(n) = at {
        v.push(n);
        at = g.nodes[n as usize].parent;
    }
    v.reverse();
    v
}
