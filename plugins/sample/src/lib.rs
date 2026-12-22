//! The sample plugin: a preview of "sample" files, a first line `SAMPLE1 <what>` and then lines
//! of tab-separated cells. `<what>` picks the view, or a way to misbehave, so that
//! coxswain-core's tests can prove each of the host's caps and checks against a real component.
//!
//! | `<what>` | Gives or does |
//! | --- | --- |
//! | `table` | the lines as a table (the first its columns), rows fetched; Reverse (a new revision) and Add a row (a proposal) |
//! | `text`, `tree`, `picture`, `pager`, `grid` | that block, its parts fetched |
//! | `state` | a count that Count raises and the view's state keeps |
//! | `busy` | a busy view that burns fuel on every tick |
//! | `svg`, `svg-ticks`, `svg-many` | an SVG picture, the file after its first line; twenty of them, each a new revision on every tick; a hundred on each of three pages |
//! | `web` | a web view of `index.html`, file 0 served; a message answered with its upper case, but `blocks` switches to blocks and a press of `to-web` back |
//! | `error` | an error message, with a line break and a direction override in it |
//! | `loop`, `grow`, `panic`, `deep` | loops, allocates, panics or recurses without end when opened |
//! | `read-loop` | reads a byte of file 0 without end when opened |
//! | `wide`, `strings` | more than an answer may hold: 70 MiB of fields; over a million strings |
//! | `app-button` | a button whose id is the app's own (`app:settings:plugins`) |
//! | `cycle` | a tree whose node is its own child |
//! | `huge-tile` | a tile whose PNG header says 20,000 pixels wide |
//! | `far` | a bytes block of a file never handed in |
//! | `nest` | a split naming a child before it |
//! | `huge-read` | asks to read 2 MiB at once |
//! | `files` | file 0 whole as bytes, a picture and media, which the apps read themselves |
//! | `text-forever`, `text-stuck` | text for Find and Ask that never ends: an empty one with a cursor one on each time, or the same cursor |
//! | `nag`, `pick`, `bidi`, `big-tiles` | a proposal on every tick; a file asked for; direction characters; tiles past what is kept |
//! | `big-pages`, `control-pages` | pages of 24 text headers of 1 MiB each: letters, or control characters |
//! | `wide-lines`, `links`, `bad-link` | 1 MiB lines fetched again and by other kinds; links to encode; a link with a direction character |
//! | `reads` | reads past the end and an unknown file, and says what it got |
//! | `parts` | text on threads (`Parallel`): a chunk a line after the first, its text the line in upper case, in two calls |
//! | `parts-overlap`, `parts-fail`, `parts-loop` | chunks that overlap; the third chunk's `work` fails; every `work` loops without end |
//!
//! The well-behaved views are built with the SDK's helpers; the misbehaving ones build the
//! contract's types by hand, as a careless plugin would.

use coxswain_plugin::coxswain::preview::host;
use coxswain_plugin::*;
use std::io::Read;

struct Sample {
    /// The manifest's read the file matched, said in its text for Find and Ask.
    kind: String,
    what: String,
    rows: Vec<Vec<String>>,
    reversed: bool,
    count: u8,
    ticks: u64,
    /// The `web` sample, opened by an app that draws web views.
    web: bool,
    /// The app offers the web view: the sample switches to it only then.
    can_web: bool,
    /// The kind of view the last event asked for, given once to `switch`.
    switch: Option<Kind>,
}

/// Recursion without end, each frame kept by the addition after the call.
#[allow(unconditional_recursion)]
fn deep(n: u64) -> u64 {
    std::hint::black_box(deep(n + 1)) + n
}

/// A PNG of 2 by 2 pixels: red, green, blue, white.
const PNG: &[u8] = &[137, 80, 78, 71, 13, 10, 26, 10, 0, 0, 0, 13, 73, 72, 68, 82, 0, 0, 0, 2, 0, 0, 0, 2, 8, 2, 0, 0, 0, 253, 212, 154, 115, 0, 0, 0, 20, 73, 68, 65, 84, 120, 156, 99, 248, 207, 192, 192, 0, 194, 12, 255, 255, 255, 255, 15, 0, 31, 238, 5, 251, 176, 184, 151, 201, 0, 0, 0, 0, 73, 69, 78, 68, 174, 66, 96, 130];

fn exact(n: usize) -> Count {
    Count::Exact(n as u64)
}

impl Sample {
    fn columns(&self) -> Vec<String> {
        self.rows.first().cloned().unwrap_or_default()
    }
    fn body(&self) -> Vec<Vec<String>> {
        let mut b: Vec<_> = self.rows.iter().skip(1).cloned().collect();
        if self.reversed {
            b.reverse();
        }
        b
    }
    fn lines(&self) -> Vec<String> {
        self.rows.iter().skip(1).map(|r| r.join("\t")).collect()
    }
}

impl Plugin for Sample {
    fn open(kind: &str, offer: &Offer, state: Option<&[u8]>) -> Result<Self, String> {
        let mut bytes = Vec::new();
        File::input().read_to_end(&mut bytes).map_err(|e| e.to_string())?;
        let text = String::from_utf8(bytes).map_err(|_| "not UTF-8".to_string())?;
        let mut lines = text.lines();
        let what = lines.next().unwrap_or("").strip_prefix("SAMPLE1 ").ok_or("not a sample file")?.to_string();
        let rows = lines.map(|l| l.split('\t').map(String::from).collect()).collect();
        match what.as_str() {
            "error" => return Err("cannot\nread \u{202E}this".into()),
            "loop" => {
                let mut n = 0u64;
                loop {
                    n = std::hint::black_box(n.wrapping_add(1));
                }
            }
            "read-loop" => loop {
                std::hint::black_box(host::read(0, 0, 1));
            },
            "grow" => {
                let mut keep: Vec<Vec<u8>> = Vec::new();
                loop {
                    keep.push(std::hint::black_box(vec![1u8; 1024 * 1024]));
                }
            }
            "panic" => panic!("on purpose"),
            "deep" => return Err(format!("{}", deep(std::hint::black_box(1)))),
            "huge-read" => return Err(format!("{:?}", host::read(0, 0, 2 * 1024 * 1024).map(|b| b.len()))),
            _ => {}
        }
        let count = state.and_then(|s| s.first().copied()).unwrap_or(0);
        let web = what == "web" && offer.kinds.contains(&Kind::Web);
        Ok(Sample { kind: kind.to_string(), what, rows, reversed: false, count, ticks: 0, web, can_web: offer.kinds.contains(&Kind::Web), switch: None })
    }

    fn kind(&self, _offer: &Offer) -> Kind {
        if self.web { Kind::Web } else { Kind::Blocks }
    }

    fn view(&self) -> View {
        let place = |id, block| Placed { id, revision: 0, block };
        let by_hand = |blocks| View { title: "sample".into(), blocks, focus: None, busy: false, ask: None, status: String::new(), state: vec![] };
        let mut v = ViewBuilder::new(&self.what);
        match self.what.as_str() {
            "table" => {
                let root = v.block(1, 0, split(false));
                v.child(root, "", 2, 0, fields([("Rows", self.body().len().to_string())]));
                v.child(root, "", 3, u32::from(self.reversed), table(&self.columns(), exact(self.body().len())));
                v.child(root, "", 4, 0, buttons(vec![button("reverse", "Reverse"), button("add", "Add a row")]));
            }
            "text" => {
                v.block(1, 0, text(exact(self.lines().len()), ""));
            }
            "tree" => {
                v.block(1, 0, tree(&["size".into()], exact(1)));
            }
            "picture" => {
                v.block(1, 0, Block::Picture(PictureBlock { width: 2, height: 2, source: PictureSource::Tiles(None), alt: "four squares".into(), regions: vec![] }));
            }
            // An SVG picture: the file after its first line, to its end, which the host draws.
            "svg" => {
                let range = Range { start: "SAMPLE1 svg\n".len() as u64, end: u64::MAX };
                v.block(1, 0, Block::Picture(PictureBlock { width: 40, height: 20, source: PictureSource::File((0, range, "image/svg+xml".into())), alt: "a red box".into(), regions: vec![] }));
            }
            "pager" => {
                v.block(1, 0, Block::Pager(PagerBlock { pages: exact(3), current: 0 }));
            }
            // A thousand pages of 24 headers of 1 MiB each, plain or of control characters.
            "big-pages" | "control-pages" => {
                v.block(1, 0, Block::Pager(PagerBlock { pages: exact(1000), current: 0 }));
            }
            "grid" => {
                let root = v.block(1, 0, split(true));
                let cells = vec![Cell { symbol: "chess:wK".into(), marks: Marks::PICKABLE }, Cell { symbol: String::new(), marks: Marks::TARGET }];
                v.child(root, "", 2, 0, Block::Grid(GridBlock { on: GridOn::Cells, keys: GridKeys::Cursor, columns: 2, rows: 1, cells, column_labels: vec!["a".into(), "b".into()], row_labels: vec![], arrows: vec![] }));
                v.child(root, "", 3, 0, Block::Timeline(TimelineBlock { steps: exact(2), current: 0 }));
            }
            "state" => {
                let root = v.block(1, 0, split(false));
                v.child(root, "", 2, 0, note(&format!("count {}", self.count)));
                v.child(root, "", 3, 0, buttons(vec![button("count", "Count")]));
                v.state(vec![self.count]);
            }
            "reads" => {
                let size = host::size(0).unwrap_or(0);
                let report = format!(
                    "at end {:?}, past end {:?}, near end {:?}, file 7 {:?} {:?}, file 1 {:?}",
                    host::read(0, size, 10).map(|b| b.len()),
                    host::read(0, size + 1, 10).map(|b| b.len()),
                    host::read(0, size - 3, 10).map(|b| b.len()),
                    host::size(7),
                    host::read(7, 0, 10).map(|b| b.len()),
                    host::read(1, 0, 100).map(|b| String::from_utf8_lossy(&b).into_owned()),
                );
                v.block(1, 0, note(&report));
            }
            "files" => {
                let root = v.block(1, 0, split(false));
                let all = Range { start: 0, end: u64::MAX };
                v.child(root, "", 2, 0, Block::Bytes(BytesBlock { file: 0, range: all }));
                v.child(root, "", 3, 0, Block::Picture(PictureBlock { width: 2, height: 2, source: PictureSource::File((0, all, "image/png".into())), alt: "file 0".into(), regions: vec![] }));
                v.child(root, "", 4, 0, Block::Media(MediaBlock { file: 0, range: all, mime: "audio/ogg".into(), alt: "file 0".into() }));
            }
            "wide-lines" => {
                v.block(1, 0, Block::Text(TextBlock { lines: exact(1000), language: String::new(), wrap: false, header: None }));
            }
            "links" => {
                v.block(1, 0, Block::Note(vec![vec![link("a", "#Größe 25%"), link("b", "https://example.org/å")]]));
            }
            "bad-link" => {
                return by_hand(vec![place(1, Block::Note(vec![vec![Span { text: "x".into(), role: Role::Link, link: Some("https://a\u{202E}b".into()) }]]))]);
            }
            "nag" => {
                v.block(1, 0, note("busy"));
                v.busy(true);
            }
            "pick" => {
                v.block(1, 0, buttons(vec![button("pick", "Compare with another file")]));
            }
            "bidi" => {
                v.block(1, 0, note("evil\u{202E}txt.exe \u{E0A0} lock"));
                v.status("\u{2066}status");
                v.ask("Delete\u{202E}all?", vec!["Yes\u{202E}".into()]);
            }
            "big-tiles" => {
                v.block(1, 0, Block::Picture(PictureBlock { width: 4096, height: 4096, source: PictureSource::Tiles(Some(2048)), alt: String::new(), regions: vec![] }));
            }
            "svg-many" => {
                v.block(1, 0, Block::Pager(PagerBlock { pages: exact(3), current: 0 }));
            }
            "svg-ticks" => {
                let root = v.block(1, 0, tabs());
                for id in 2..22 {
                    let range = Range { start: "SAMPLE1 svg-ticks\n".len() as u64, end: u64::MAX };
                    v.child(root, "svg", id, self.ticks as u32, Block::Picture(PictureBlock { width: 8, height: 8, source: PictureSource::File((0, range, "image/svg+xml".into())), alt: String::new(), regions: vec![] }));
                }
                v.busy(true);
            }
            "busy" => {
                v.block(1, 0, note(&format!("ticks {}", self.ticks)));
                v.busy(true);
            }
            "web" if !self.web => {
                v.block(1, 0, note("a web view, in the desktop app"));
            }
            "web" => {
                v.block(1, 0, Block::Web(WebBlock { entry: "index.html".into(), serves: vec![(0, Range { start: 0, end: u64::MAX })] }));
            }
            "wide" => {
                return by_hand(vec![place(1, Block::Fields((0..1000).map(|i| Field { name: i.to_string(), value: "x".repeat(70 * 1024), role: Role::Plain }).collect()))]);
            }
            "strings" => {
                return by_hand(vec![place(1, Block::Note(vec![vec![Span { text: String::new(), role: Role::Plain, link: None }; 4096]; 256]))]);
            }
            "app-button" => {
                return by_hand(vec![place(1, Block::Buttons(ButtonsBlock { buttons: vec![button("app:settings:plugins", "Settings")] }))]);
            }
            "cycle" => {
                return by_hand(vec![place(1, Block::Tree(TreeBlock { columns: vec![], roots: exact(1), sorted: None }))]);
            }
            "huge-tile" => {
                return by_hand(vec![place(1, Block::Picture(PictureBlock { width: 2, height: 2, source: PictureSource::Tiles(None), alt: String::new(), regions: vec![] }))]);
            }
            "far" => {
                return by_hand(vec![place(1, Block::Bytes(BytesBlock { file: 9, range: Range { start: 0, end: 10 } }))]);
            }
            "nest" => {
                return by_hand(vec![place(1, Block::Split(SplitBlock { across: true, children: vec![0], shares: vec![100] }))]);
            }
            other => {
                v.block(1, 0, note(&format!("unknown sample: {other}")));
            }
        }
        v.finish()
    }

    fn switch(&mut self) -> Option<Kind> {
        self.switch.take()
    }

    fn event(&mut self, event: Event) -> Result<Reply, String> {
        Ok(match event {
            Event::Press((id, _)) if id == "reverse" => {
                self.reversed = !self.reversed;
                Reply::View
            }
            Event::Press((id, _)) if id == "add" => Reply::Propose(Proposal { summary: "Add a row".into(), change: Change::Append(6) }),
            Event::Press((id, _)) if id == "count" => {
                self.count = self.count.wrapping_add(1);
                Reply::View
            }
            Event::Tick if self.what == "svg-ticks" => {
                self.ticks += 1;
                Reply::View
            }
            Event::Tick if self.what == "busy" => {
                // Some 100,000 instructions' worth of fuel.
                let mut n = 0u64;
                for i in 0..30_000u64 {
                    n = std::hint::black_box(n.wrapping_add(i));
                }
                std::hint::black_box(n);
                self.ticks += 1;
                Reply::View
            }
            // Asks the user something on every tick and message: never let through.
            Event::Tick | Event::Message(_) if self.what == "nag" => Reply::Propose(Proposal { summary: "now".into(), change: Change::Append(1) }),
            Event::Press((id, _)) if id == "redraw" => Reply::View,
            Event::Press((id, _)) if id == "pick" => Reply::PickFile("Another file".into()),
            Event::Press((id, _)) if id == "slow" => loop {
                std::hint::black_box(0u8);
            },
            // The web view's message "blocks" switches to blocks, and a press of `to-web` back.
            Event::Message(m) if self.what == "web" && m == "blocks" => {
                self.web = false;
                self.switch = Some(Kind::Blocks);
                Reply::View
            }
            Event::Press((id, _)) if self.what == "web" && id == "to-web" => {
                self.web = self.can_web;
                self.switch = Some(Kind::Web);
                Reply::View
            }
            Event::Message(m) => Reply::Message(m.to_uppercase()),
            _ => Reply::Same,
        })
    }

    fn fetch(&mut self, _block: u32, revision: u32, want: Want) -> Result<Chunk, String> {
        let take = |r: &Range| (r.start as usize, (r.end - r.start) as usize);
        Ok(match (self.what.as_str(), want) {
            ("table", Want::Rows(r)) => {
                if revision != u32::from(self.reversed) {
                    return Err("stale".into());
                }
                let (s, n) = take(&r);
                let cols = self.columns().len();
                chunk(Got::Rows(self.body().iter().skip(s).take(n).map(|row| row_of(row, cols)).collect()))
            }
            // Asked for one line, answers 1 MiB lines, as many as it may.
            ("wide-lines", Want::Lines(r)) => chunk(Got::Lines((r.start..r.end).map(|_| vec![span("x".repeat(65_520), Role::Plain); 16]).collect())),
            ("wide-lines", Want::Hits(_)) => chunk(Got::Hits(vec![0])),
            ("text", Want::Lines(r)) => {
                let (s, n) = take(&r);
                chunk(Got::Lines(self.lines().into_iter().skip(s).take(n).map(plain).collect()))
            }
            ("grid", Want::Lines(r)) => {
                let (s, n) = take(&r);
                chunk(Got::Lines(["a1-b1", "b1-a1"].into_iter().skip(s).take(n).map(plain).collect()))
            }
            ("tree", Want::Children((parent, _))) => {
                let node = |id, label: &str, kids| Node { id, label: plain(label), cells: vec!["1 KiB".into()], children: exact(kids) };
                chunk(Got::Nodes(match parent {
                    None => vec![node(1, "root", 1)],
                    Some(1) => vec![node(2, "leaf", 0)],
                    _ => vec![],
                }))
            }
            ("cycle", Want::Children((parent, _))) => {
                let id = parent.unwrap_or(1);
                chunk(Got::Nodes(vec![Node { id, label: plain("again"), cells: vec![], children: exact(1) }]))
            }
            ("picture", Want::Tile(_)) => chunk(Got::Tile(PNG.to_vec())),
            ("huge-tile", Want::Tile(_)) => {
                let mut png = PNG[..16].to_vec();
                png.extend(20_000u32.to_be_bytes());
                png.extend(1u32.to_be_bytes());
                png.extend(&PNG[24..]);
                chunk(Got::Tile(png))
            }
            ("pager", Want::Page(n)) => {
                let mut v = ViewBuilder::new("page");
                let root = v.block(10 + n as u32, 0, split(false));
                v.child(root, "", 20 + n as u32, 0, note(&format!("page {}", n + 1)));
                v.child(root, "", 30 + n as u32, 0, text(exact(1), ""));
                chunk(Got::Page(v.finish()))
            }
            ("big-pages" | "control-pages", Want::Page(_)) => {
                let c = if self.what == "big-pages" { "h" } else { "\u{1}" };
                let place = |id, block| Placed { id, revision: 0, block };
                let mut blocks = vec![place(10, Block::Tabs(TabsBlock { labels: vec![String::new(); 24], children: (1..=24).collect(), shown: 0 }))];
                blocks.extend((1..=24).map(|i| place(10 + i, Block::Text(TextBlock { lines: exact(0), language: String::new(), wrap: false, header: Some(c.repeat(1 << 20)) }))));
                chunk(Got::Page(View { title: String::new(), blocks, focus: None, busy: false, ask: None, status: String::new(), state: vec![] }))
            }
            // Page n: tabs (id 1000 + 200n) of a hundred SVG pictures (ids 1001 + 200n on).
            ("svg-many", Want::Page(n)) => {
                let mut v = ViewBuilder::new("page");
                let base = 1000 + 200 * n as u32;
                let root = v.block(base, 0, tabs());
                for i in 1..=100 {
                    let range = Range { start: "SAMPLE1 svg-many\n".len() as u64, end: u64::MAX };
                    v.child(root, "svg", base + i, 0, Block::Picture(PictureBlock { width: 8, height: 8, source: PictureSource::File((0, range, "image/svg+xml".into())), alt: String::new(), regions: vec![] }));
                }
                chunk(Got::Page(v.finish()))
            }
            ("pager", Want::Lines(_)) => chunk(Got::Lines(vec![plain("a line of a page")])),
            ("big-tiles", Want::Tile(_)) => {
                // A 2,048-pixel tile padded to 20 MiB: within a tile's limits, past what is kept.
                let mut png = PNG[..16].to_vec();
                png.extend(2048u32.to_be_bytes());
                png.extend(2048u32.to_be_bytes());
                png.extend(&PNG[24..]);
                png.resize(20 << 20, 0);
                chunk(Got::Tile(png))
            }
            _ => return Err("nothing to fetch".into()),
        })
    }

    fn text(&mut self, cursor: u64) -> Result<(String, Option<u64>), String> {
        match self.what.as_str() {
            // Never done: nothing, with a cursor one further each time; or the same cursor.
            "text-forever" => return Ok((String::new(), Some(cursor + 1))),
            "text-stuck" => return Ok(("x".into(), Some(cursor))),
            _ => {}
        }
        // Two calls: the lines, then the read's id.
        Ok(match cursor {
            0 => (self.lines().join("\n"), Some(1)),
            _ => (format!("\n{} text", self.kind), None),
        })
    }

    fn proposed(&mut self, offset: u64, length: u32) -> Result<Vec<u8>, String> {
        // Six bytes: a row, a blank line and a mark.
        Ok(b"x\ty\n\n!".iter().copied().skip(offset as usize).take(length as usize).collect())
    }

    fn decided(&mut self, saved: bool) -> Result<Reply, String> {
        if saved {
            self.rows.push(vec!["x".into(), "y".into()]);
        }
        Ok(Reply::View)
    }
}

coxswain_plugin::export!(Sample);

/// The whole of file 0 and its first line's `<what>`.
fn input() -> Result<(Vec<u8>, String), String> {
    let mut bytes = Vec::new();
    File::input().read_to_end(&mut bytes).map_err(|e| e.to_string())?;
    let first = bytes.split(|&b| b == b'\n').next().unwrap_or_default();
    let what = String::from_utf8_lossy(first).strip_prefix("SAMPLE1 ").unwrap_or_default().to_string();
    Ok((bytes, what))
}

impl Parallel for Sample {
    fn split(_kind: &str, parts: u32) -> Result<Vec<(u64, u64)>, String> {
        let (bytes, what) = input()?;
        if !what.starts_with("parts") {
            return Ok(vec![]);
        }
        // A chunk a line, the newline with it, after the first line.
        let mut chunks = vec![];
        let mut at = bytes.iter().position(|&b| b == b'\n').map_or(bytes.len(), |n| n + 1);
        while at < bytes.len() && chunks.len() < parts as usize {
            let end = bytes[at..].iter().position(|&b| b == b'\n').map_or(bytes.len(), |n| at + n + 1);
            chunks.push((at as u64, (end - at) as u64));
            at = end;
        }
        if what == "parts-overlap" && chunks.len() > 1 {
            chunks[1].0 -= 1;
        }
        Ok(chunks)
    }

    fn work(_kind: &str, offset: u64, length: u64, cursor: u64) -> Result<(String, Option<u64>), String> {
        let (_, what) = input()?;
        match what.as_str() {
            "parts-loop" => {
                let mut n = 0u64;
                loop {
                    n = std::hint::black_box(n.wrapping_add(1));
                }
            }
            "parts-fail" if offset > 0 && cursor == 0 => {
                // The third chunk: a line starting `3`.
                let b = host::read(0, offset, 1).unwrap_or_default();
                if b == b"3" {
                    return Err("chunk three refused".into());
                }
            }
            _ => {}
        }
        let b = host::read(0, offset, length as u32).ok_or("no such chunk")?;
        let line = String::from_utf8_lossy(&b).to_uppercase();
        // Two calls: the line without its newline, then the newline.
        Ok(match cursor {
            0 => (line.trim_end_matches('\n').to_string(), Some(1)),
            _ => (if line.ends_with('\n') { "\n".into() } else { String::new() }, None),
        })
    }
}

coxswain_plugin::export_parallel!(Sample);
