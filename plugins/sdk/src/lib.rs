//! Write a [Coxswain](https://github.com/mwo-dk/coxswain) plugin in Rust.
//!
//! A plugin previews a file format Coxswain does not read itself. Coxswain opens a *session* on
//! the file when its preview opens; the plugin answers with a *view*, a list of building blocks
//! Coxswain draws in both apps (notes, fields, text, tables, trees, pictures, pages, steps, grids,
//! buttons, choices), or a sealed web page in the desktop app. Each thing the user does (a step,
//! a pick, a button) is an event the plugin answers with the next view. Large blocks are never
//! sent whole: a view says how many lines or rows there are, and Coxswain fetches what is on
//! screen. The plugin runs as a sealed WebAssembly component: it gets the files it is handed,
//! read-only and by number, and nothing else (no files, network or real time; WASI, if a plugin
//! imports it, is sealed).
//!
//! This crate holds:
//!
//! - the contract's bindings, generated from `preview.wit` (Coxswain's `wit/preview.wit`): the
//!   types ([`View`], [`Block`], [`Event`], [`Next`], [`Want`], [`Chunk`] …);
//! - the [`Plugin`] trait a plugin implements, and [`export!`] that makes it the component's
//!   export;
//! - [`File`], a file handed in, with [`std::io::Read`] and [`std::io::Seek`];
//! - [`ViewBuilder`] and helpers ([`note`], [`fields`], [`text`], [`table`], [`tree`],
//!   [`buttons`], [`plain`], [`span`]) that keep within the host's [`limits`]: Coxswain refuses
//!   a view past a limit as a whole.
//!
//! Plugins are a preview: they run only in a Coxswain built with plugins on.
//!
//! # A plugin
//!
//! `Cargo.toml`:
//!
//! ```toml
//! [package]
//! name = "csv-preview"
//! version = "0.1.0"
//! edition = "2024"
//!
//! [lib]
//! crate-type = ["cdylib"]
//!
//! [dependencies]
//! # Released with Coxswain, in step with its version. Before the contract is 1.0 it can change
//! # between Coxswain's minors: `~` keeps the plugin on the minor it was tested with.
//! coxswain-plugin = "~3.1"
//! ```
//!
//! `src/lib.rs`, a CSV file as a table whose rows Coxswain fetches as the user scrolls:
//!
//! ```no_run
//! use coxswain_plugin::*;
//! use std::io::{BufRead, BufReader};
//!
//! struct Csv {
//!     columns: Vec<String>,
//!     rows: Vec<Vec<String>>,
//! }
//!
//! impl Plugin for Csv {
//!     fn open(_kind: &str, _offer: &Offer, _state: Option<&[u8]>) -> Result<Self, String> {
//!         let mut lines = BufReader::new(File::input()).lines().map_while(Result::ok);
//!         let columns = lines.next().ok_or("an empty file")?.split(',').map(String::from).collect();
//!         let rows = lines.map(|l| l.split(',').map(String::from).collect()).collect();
//!         Ok(Csv { columns, rows })
//!     }
//!
//!     fn view(&self) -> View {
//!         let mut v = ViewBuilder::new("CSV");
//!         v.block(1, 0, table(&self.columns, Count::Exact(self.rows.len() as u64)));
//!         v.finish()
//!     }
//!
//!     fn fetch(&mut self, _block: u32, _revision: u32, want: Want) -> Result<Chunk, String> {
//!         let Want::Rows(r) = want else { return Err("not asked for".into()) };
//!         let rows = self.rows.iter().skip(r.start as usize).take((r.end - r.start) as usize);
//!         Ok(chunk(Got::Rows(rows.map(|row| row_of(row, self.columns.len())).collect())))
//!     }
//! }
//!
//! coxswain_plugin::export!(Csv);
//! ```
//!
//! # Building the component
//!
//! ```sh
//! rustup target add wasm32-unknown-unknown
//! cargo build --release --target wasm32-unknown-unknown
//! cargo install wasm-tools
//! wasm-tools component new target/wasm32-unknown-unknown/release/csv_preview.wasm -o csv-preview.wasm
//! ```
//!
//! Build for `wasm32-unknown-unknown`: the component imports nothing but the contract. A
//! `wasm32-wasip2` build imports WASI too, which Coxswain gives sealed (no files, network or real
//! time; stdout and stderr shown by `coxswain --plugin test`). The package is a folder holding
//! `csv-preview.wasm` and its `plugin.toml`; `coxswain --plugin test` runs it on files and checks
//! every answer against the contract.

// The contract and the limits are copies of coxswain-core's (`wit/preview.wit`,
// `src/plugins/limits.rs`), so the published crate holds them; CI checks they are the same.

// The generated code names this crate by its name, from inside it too.
extern crate self as coxswain_plugin;

wit_bindgen::generate!({
    world: "switcher",
    path: "wit",
    pub_export_macro: true,
    export_macro_name: "__export_switcher",
    default_bindings_module: "coxswain_plugin",
    runtime_path: "coxswain_plugin::__rt",
});

#[doc(hidden)]
pub use wit_bindgen::rt as __rt;

/// The bindings of `parallel.wit`'s `threads` world: [`Parallel`] and [`export_parallel!`].
#[doc(hidden)]
pub mod threads {
    wit_bindgen::generate!({
        world: "threads",
        path: "wit",
        pub_export_macro: true,
        export_macro_name: "__export_threads",
        default_bindings_module: "coxswain_plugin::threads",
        runtime_path: "coxswain_plugin::__rt",
    });
}

pub use coxswain::preview::types::{
    App, Ask, Block, BytesBlock, ButtonsBlock, Button, Cell, Change, ChoiceBlock, Chunk, Count, Event, Field, File as FileNumber,
    Got, GridBlock, GridKeys, GridOn, Kind, Line, Marked, Marks, MediaBlock, Next, Node, Offer, PagerBlock, PictureBlock, PictureSource,
    Placed, Proposal, Range, Region, Role, Span, SplitBlock, Step, TableBlock, TabsBlock, Target, TextBlock, TimelineBlock,
    TreeBlock, View, Want, WebBlock,
};

/// The contract's limits, as Coxswain checks them (the same file as Coxswain's own).
pub mod limits {
    include!("limits.rs");
}

use coxswain::preview::host;
use exports::coxswain::preview::preview as exported;
use exports::coxswain::preview::switching;
use limits::*;
use std::cell::RefCell;
use std::io;

/// What a plugin implements: one value of it is one session on a file, alive while its preview
/// is open. Coxswain calls `open` when the preview opens (and again, with the last view's
/// `state`, when it reopens a session it stopped while idle), then `view` for what to draw, and
/// each user event with `event`. An error is a short message for the user (at most 1 KiB is
/// shown); the session goes on.
pub trait Plugin: Sized + 'static {
    /// Opens file 0 ([`File::input`]) for `offer`'s app. `kind` is the id of the manifest's
    /// `[[reads]]` entry the file matched; `state` the last view's state on a reopen.
    fn open(kind: &str, offer: &Offer, state: Option<&[u8]>) -> Result<Self, String>;

    /// The kind of view this session gives, one of `offer.kinds` and of the manifest's `kinds`:
    /// by default blocks.
    fn kind(&self, _offer: &Offer) -> Kind {
        Kind::Blocks
    }

    /// The view now. Called after `open` and after each event answered with [`Reply::View`], as
    /// the new kind's view after a [`Plugin::switch`].
    fn view(&self) -> View;

    /// A kind of view to change to, asked after each answer of [`Reply::View`]: the other one the
    /// app offered (`web` to blocks, or back). Coxswain is then sent [`Plugin::view`] as the new
    /// kind's view. Refused, the view kept, for the kind shown or one not in `offer.kinds` or the
    /// manifest's `kinds`: change the plugin's own kind only to one `offer.kinds` holds, or its
    /// next view is of the wrong kind. Only a `Reply::View` asks: a kind kept for it by an event
    /// answered otherwise waits for the next one. By default none: the kind stays.
    fn switch(&mut self) -> Option<Kind> {
        None
    }

    /// A user event: by default nothing changes.
    fn event(&mut self, _event: Event) -> Result<Reply, String> {
        Ok(Reply::Same)
    }

    /// Part of a large block the view named (its id and revision): what is on screen. A
    /// revision the block no longer has is answered with `Err("stale")`.
    fn fetch(&mut self, _block: u32, _revision: u32, _want: Want) -> Result<Chunk, String> {
        Err("nothing to fetch".into())
    }

    /// Opens file 0 for its text only, for Find and Ask: by default as for a preview in the
    /// terminal app.
    fn open_text(kind: &str) -> Result<Self, String> {
        Self::open(kind, &Offer { app: App::Terminal, kinds: vec![Kind::Blocks], language: "en".into(), width: 80, height: 24 }, None)
    }

    /// Text for Find and Ask from `cursor` (0 at the start), at most 1 MiB a call: the text and
    /// the next cursor, none at the end. By default none.
    fn text(&mut self, _cursor: u64) -> Result<(String, Option<u64>), String> {
        Ok((String::new(), None))
    }

    /// Bytes of the last proposal from `offset`, at most `length` (only for a plugin whose
    /// manifest says `edits = true`).
    fn proposed(&mut self, _offset: u64, _length: u32) -> Result<Vec<u8>, String> {
        Err("nothing proposed".into())
    }

    /// What the user decided about the last proposal.
    fn decided(&mut self, _saved: bool) -> Result<Reply, String> {
        Ok(Reply::Same)
    }
}

/// The answer to an event: [`Next`] with the new view taken from [`Plugin::view`].
pub enum Reply {
    /// The view changed: Coxswain is sent [`Plugin::view`].
    View,
    /// Nothing changed.
    Same,
    /// A change to file 0, which Coxswain shows, asks about and saves.
    Propose(Proposal),
    /// Ask the user for another file, with this prompt.
    PickFile(String),
    /// A message to the sealed web view.
    Message(String),
}

#[doc(hidden)]
pub use exported::Guest as __Guest;

#[doc(hidden)]
pub struct Session<T>(RefCell<T>);

impl<T: Plugin> Session<T> {
    fn next(&self, r: Reply) -> Next {
        match r {
            Reply::View => {
                // Its own statement: a `match` on it would hold the mutable borrow into `view`.
                let switch = self.0.borrow_mut().switch();
                match switch {
                    Some(k) => Next::Switch(k),
                    None => Next::View(self.0.borrow().view()),
                }
            }
            Reply::Same => Next::Same,
            Reply::Propose(p) => Next::Propose(p),
            Reply::PickFile(p) => Next::PickFile(clip(p, MAX_NAME)),
            Reply::Message(m) => Next::Reply(m),
        }
    }
}

impl<T: Plugin> exported::GuestSession for Session<T> {
    fn open(kind: String, offer: Offer, state: Option<Vec<u8>>) -> Result<(exported::Session, Kind, View), String> {
        let t = T::open(&kind, &offer, state.as_deref())?;
        let (k, v) = (t.kind(&offer), t.view());
        Ok((exported::Session::new(Session(RefCell::new(t))), k, v))
    }
    fn open_text(kind: String) -> Result<exported::Session, String> {
        Ok(exported::Session::new(Session(RefCell::new(T::open_text(&kind)?))))
    }
    fn event(&self, event: Event) -> Result<Next, String> {
        let r = self.0.borrow_mut().event(event)?;
        Ok(self.next(r))
    }
    fn fetch(&self, block: u32, revision: u32, want: Want) -> Result<Chunk, String> {
        self.0.borrow_mut().fetch(block, revision, want)
    }
    fn text(&self, cursor: u64) -> Result<(String, Option<u64>), String> {
        let (t, next) = self.0.borrow_mut().text(cursor)?;
        Ok((clip(t, MAX_CHUNK), next))
    }
    fn proposed(&self, offset: u64, length: u32) -> Result<Vec<u8>, String> {
        self.0.borrow_mut().proposed(offset, length.min(MAX_CHUNK as u32))
    }
    fn decided(&self, saved: bool) -> Result<Next, String> {
        let r = self.0.borrow_mut().decided(saved)?;
        Ok(self.next(r))
    }
}

#[doc(hidden)]
pub use switching::Guest as __Switching;

/// `switching::switched`: the session's view after its `Plugin::switch`.
#[doc(hidden)]
pub fn __switched<T: Plugin>(session: exported::SessionBorrow<'_>, _kind: Kind) -> Result<View, String> {
    Ok(session.get::<Session<T>>().0.borrow().view())
}

/// Makes `$t`, a type implementing [`Plugin`], the component's export.
#[macro_export]
macro_rules! export {
    ($t:ty) => {
        #[doc(hidden)]
        struct __CoxswainPlugin;
        impl $crate::__Guest for __CoxswainPlugin {
            type Session = $crate::Session<$t>;
        }
        impl $crate::__Switching for __CoxswainPlugin {
            fn switched(session: $crate::__SessionBorrow<'_>, kind: $crate::Kind) -> ::core::result::Result<$crate::View, ::std::string::String> {
                $crate::__switched::<$t>(session, kind)
            }
        }
        $crate::__export_switcher!(__CoxswainPlugin with_types_in $crate);
    };
}

/// What a plugin also implements to have Find and Ask read a large file on several threads
/// (`parallel.wit`): Coxswain calls `split` once, then `work` on each chunk, a few at a time, each
/// in a sealed instance of its own (its own memory: nothing a call keeps in a `static` is seen by
/// the others), and joins the chunks' texts in their order. Without it, or when `split` gives
/// fewer than two chunks, the text comes from [`Plugin::open_text`] and [`Plugin::text`].
pub trait Parallel: 'static {
    /// File 0 ([`File::input`]) cut into at most `parts` chunks, each an offset and a length in
    /// bytes: at least a byte each, in order, not overlapping, within the file.
    fn split(kind: &str, parts: u32) -> Result<Vec<(u64, u64)>, String>;

    /// The text of the chunk at `offset`, `length` bytes long, from `cursor` (0 at the chunk's
    /// start), at most 1 MiB a call: the text and the next cursor, none at the chunk's end.
    fn work(kind: &str, offset: u64, length: u64, cursor: u64) -> Result<(String, Option<u64>), String>;
}

#[doc(hidden)]
pub struct __Parallel<T>(std::marker::PhantomData<T>);

impl<T: Parallel> threads::exports::coxswain::preview::parallel::Guest for __Parallel<T> {
    fn split(kind: String, parts: u32) -> Result<Vec<(u64, u64)>, String> {
        let mut c = T::split(&kind, parts)?;
        c.truncate(parts as usize);
        Ok(c)
    }
    fn work(kind: String, offset: u64, length: u64, cursor: u64) -> Result<(String, Option<u64>), String> {
        let (t, next) = T::work(&kind, offset, length, cursor)?;
        Ok((clip(t, MAX_CHUNK), next))
    }
}

/// Makes `$t`, a type implementing [`Parallel`], the component's `parallel` export, beside
/// [`export!`]'s.
#[macro_export]
macro_rules! export_parallel {
    ($t:ty) => {
        #[doc(hidden)]
        type __CoxswainParallel = $crate::__Parallel<$t>;
        $crate::threads::__export_threads!(__CoxswainParallel with_types_in $crate::threads);
    };
}

#[doc(hidden)]
pub use exported::SessionBorrow as __SessionBorrow;

/// A file Coxswain handed in: read-only, by number. [`File::input`] is the file asked about;
/// [`File::companion`] its companions, in the order the manifest's `companions` names them;
/// [`File::open`] any number, a file the user picked for the session included.
///
/// Reads go to the host at most 1 MiB at a time; wrap it in a [`std::io::BufReader`] for many
/// small reads.
#[derive(Debug, Clone)]
pub struct File {
    number: u32,
    size: u64,
    at: u64,
}

impl File {
    /// The file the plugin is asked to preview.
    pub fn input() -> File {
        File::open(0).unwrap_or(File { number: 0, size: 0, at: 0 })
    }

    /// Companion `n` (1 for the first the manifest names); none when it is not there.
    pub fn companion(n: u32) -> Option<File> {
        File::open(n).filter(|_| n > 0)
    }

    /// File `number`; none when the plugin was handed no such file.
    pub fn open(number: u32) -> Option<File> {
        host::size(number).map(|size| File { number, size, at: 0 })
    }

    /// Its number, as a `bytes`, `media` or `web` block names it.
    pub fn number(&self) -> u32 {
        self.number
    }

    /// Its size in bytes.
    pub fn size(&self) -> u64 {
        self.size
    }

    /// Up to `length` bytes from `offset` (at most [`limits::MAX_READ`] are asked for at once),
    /// without moving the position: fewer at the end, none past it.
    pub fn read_at(&self, offset: u64, length: u32) -> Vec<u8> {
        host::read(self.number, offset, length.min(MAX_READ)).unwrap_or_default()
    }
}

impl io::Read for File {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let left = self.size.saturating_sub(self.at);
        let want = (buf.len() as u64).min(left).min(u64::from(MAX_READ)) as u32;
        if want == 0 {
            return Ok(0);
        }
        let got = host::read(self.number, self.at, want).ok_or_else(|| io::Error::other("the file is not there"))?;
        let n = got.len().min(buf.len());
        buf[..n].copy_from_slice(&got[..n]);
        self.at += n as u64;
        Ok(n)
    }
}

impl io::Seek for File {
    fn seek(&mut self, to: io::SeekFrom) -> io::Result<u64> {
        let at = match to {
            io::SeekFrom::Start(n) => Some(n),
            io::SeekFrom::End(d) => self.size.checked_add_signed(d),
            io::SeekFrom::Current(d) => self.at.checked_add_signed(d),
        };
        let at = at.ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "seek out of range"))?;
        self.at = at;
        Ok(at)
    }
}

/// `s` cut to at most `max` bytes, at a character's edge.
pub fn clip(mut s: String, max: usize) -> String {
    if s.len() > max {
        let mut end = max;
        while !s.is_char_boundary(end) {
            end -= 1;
        }
        s.truncate(end);
    }
    s
}

/// `v` cut to at most `max` items.
fn most<T>(mut v: Vec<T>, max: usize) -> Vec<T> {
    v.truncate(max);
    v
}

/// A run of text in a role, cut to its limit.
pub fn span(text: impl Into<String>, role: Role) -> Span {
    Span { text: clip(text.into(), MAX_SPAN), role, link: None }
}

/// A link: `text` that goes to `to` (a web address opens in the user's browser once they agree;
/// anything else comes back as [`Event::Follow`]).
pub fn link(text: impl Into<String>, to: impl Into<String>) -> Span {
    Span { text: clip(text.into(), MAX_SPAN), role: Role::Link, link: Some(clip(to.into(), MAX_LINK)) }
}

/// A line of plain text.
pub fn plain(text: impl Into<String>) -> Line {
    vec![span(text, Role::Plain)]
}

/// A short text, its lines as written, in all at most 64 KiB.
pub fn note(text: &str) -> Block {
    let text = clip(text.to_string(), MAX_SPAN);
    Block::Note(most(text.lines().map(plain).collect(), MAX_LIST))
}

/// Name and value pairs, each cut to its limit, at most 256.
pub fn fields<N: Into<String>, V: Into<String>>(pairs: impl IntoIterator<Item = (N, V)>) -> Block {
    Block::Fields(pairs.into_iter().take(MAX_LIST).map(|(n, v)| Field { name: clip(n.into(), MAX_NAME), value: clip(v.into(), MAX_SPAN), role: Role::Plain }).collect())
}

/// A text block of `lines` lines, fetched as [`Want::Lines`]; `language` ("rust", "json") asks
/// Coxswain to highlight it, empty for the plugin's own roles.
pub fn text(lines: Count, language: &str) -> Block {
    Block::Text(TextBlock { lines, language: clip(language.into(), MAX_NAME), wrap: false, header: None })
}

/// A table of `columns` and `rows` rows, fetched as [`Want::Rows`]; no sort, no query.
pub fn table(columns: &[String], rows: Count) -> Block {
    Block::Table(TableBlock { columns: names(columns), rows, sorted: None, query: None })
}

/// A tree of `roots` roots with `columns` after the label, fetched as [`Want::Children`].
pub fn tree(columns: &[String], roots: Count) -> Block {
    Block::Tree(TreeBlock { columns: most(names(columns), MAX_TREE_COLUMNS), roots, sorted: None })
}

fn names(v: &[String]) -> Vec<String> {
    v.iter().take(MAX_LIST).map(|s| clip(s.clone(), MAX_NAME)).collect()
}

/// A button: its id (sent back in [`Event::Press`]; never starting with `app:`) and label.
pub fn button(id: &str, label: &str) -> Button {
    Button { id: clip(id.into(), MAX_NAME), label: clip(label.into(), MAX_NAME), key: String::new(), enabled: true, prompt: String::new(), value: String::new(), tip: String::new() }
}

/// A row of buttons, at most 256.
pub fn buttons(b: Vec<Button>) -> Block {
    Block::Buttons(ButtonsBlock { buttons: most(b, MAX_LIST) })
}

/// A table row: one line a cell, exactly `columns` of them (cut, or filled with empty cells),
/// each cut to 64 KiB.
pub fn row_of(cells: &[String], columns: usize) -> Vec<Line> {
    (0..columns).map(|i| plain(cells.get(i).cloned().unwrap_or_default())).collect()
}

/// A fetch's answer without marks.
pub fn chunk(got: Got) -> Chunk {
    Chunk { got, marks: vec![], numbers: vec![] }
}

/// A view built block by block: [`ViewBuilder::block`] adds one and gives its index;
/// [`ViewBuilder::child`] adds one under a container (a split or tabs) at a later index, as
/// the contract wants. Block 0 is the root: with more than one block, make it a container.
pub struct ViewBuilder {
    view: View,
}

impl ViewBuilder {
    pub fn new(title: &str) -> ViewBuilder {
        ViewBuilder { view: View { title: clip(title.into(), MAX_TITLE), blocks: vec![], focus: None, busy: false, ask: None, status: String::new(), state: vec![] } }
    }

    /// Adds a block with its id (unique in the session) and revision; its index.
    pub fn block(&mut self, id: u32, revision: u32, block: Block) -> u32 {
        self.view.blocks.push(Placed { id, revision, block });
        self.view.blocks.len() as u32 - 1
    }

    /// Adds a block under the container at `parent` (a split, which then shares its space
    /// evenly, at most 8; or tabs, with the tab's `label`); its index. None, and nothing added,
    /// when `parent` is no container or a split already has 8: a block no container holds would
    /// break the view.
    pub fn child(&mut self, parent: u32, label: &str, id: u32, revision: u32, block: Block) -> Option<u32> {
        let takes = match self.view.blocks.get(parent as usize).map(|p| &p.block) {
            Some(Block::Split(s)) => s.children.len() < MAX_SPLIT,
            Some(Block::Tabs(t)) => t.children.len() < MAX_LIST,
            _ => false,
        };
        if !takes {
            return None;
        }
        let at = self.block(id, revision, block);
        match self.view.blocks.get_mut(parent as usize).map(|p| &mut p.block) {
            Some(Block::Split(s)) => {
                s.children.push(at);
                let n = s.children.len() as u8;
                s.shares = (0..n).map(|i| 100 / n + u8::from(i < 100 % n)).collect();
            }
            Some(Block::Tabs(t)) => {
                t.children.push(at);
                t.labels.push(clip(label.into(), MAX_NAME));
            }
            _ => {}
        }
        Some(at)
    }

    /// A line for the status bar.
    pub fn status(&mut self, s: &str) -> &mut Self {
        self.view.status = clip(s.into(), MAX_NAME);
        self
    }

    /// Work still going on that changes the view by itself: Coxswain sends [`Event::Tick`].
    pub fn busy(&mut self, busy: bool) -> &mut Self {
        self.view.busy = busy;
        self
    }

    /// What `open` is handed back when Coxswain reopens the session (at most 64 KiB, else none).
    pub fn state(&mut self, state: Vec<u8>) -> &mut Self {
        self.view.state = if state.len() <= MAX_STATE { state } else { vec![] };
        self
    }

    /// A question to answer before anything else.
    pub fn ask(&mut self, question: &str, options: Vec<String>) -> &mut Self {
        self.view.ask = Some(Ask { question: clip(question.into(), MAX_NAME), options: names(&options) });
        self
    }

    pub fn finish(self) -> View {
        self.view
    }
}

/// A split of the blocks after it, side by side (`across`) or one above another.
pub fn split(across: bool) -> Block {
    Block::Split(SplitBlock { across, children: vec![], shares: vec![] })
}

/// Tabs of the blocks after it.
pub fn tabs() -> Block {
    Block::Tabs(TabsBlock { labels: vec![], children: vec![], shown: 0 })
}

#[cfg(test)]
mod tests;
