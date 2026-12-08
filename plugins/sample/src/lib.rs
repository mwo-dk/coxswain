//! The sample plugin: a reader of "sample" files, a first line `SAMPLE1 <what>` and then lines of
//! tab-separated cells. `<what>` picks the kind of preview, or a way to misbehave, so that
//! coxswain-core's tests can prove each of the host's limits against a real component.
//!
//! | `<what>` | Returns or does |
//! | --- | --- |
//! | `table` | the lines as a table, the first line its columns |
//! | `text`, `tree`, `picture`, `game` | that kind |
//! | `error` | an error message, with a line break and a direction override in it |
//! | `loop` | loops for ever |
//! | `grow` | allocates until it is stopped |
//! | `panic` | panics |
//! | `deep` | recurses without end |
//! | `rows` | 1,001 rows, one more than the contract allows |
//! | `wide`, `tiny`, `long` | more than a result may hold: wide cells, 2 million rows, 70 MiB of text |
//! | `far` | reads past the end and an unknown file, and says what it got |
//! | `huge` | asks to read 2 MiB at once |
//! | `full-table`, `full-tree` | far more than fits, through the SDK's builders, which keep within the limits |
//!
//! The well-behaved kinds are built with the SDK's helpers; the misbehaving ones build the
//! contract's types by hand, as a careless plugin would.

use coxswain_plugin::coxswain::plugin::host;
use coxswain_plugin::{
    Board, Content, File, GameBuilder, PictureFormat, Preview, Reader, Table, TableBuilder,
    TreeBuilder,
};
use std::io::Read;

struct Sample;

/// Recursion without end, each frame kept by the addition after the call.
#[allow(unconditional_recursion)]
fn deep(n: u64) -> u64 {
    std::hint::black_box(deep(n + 1)) + n
}

fn preview(title: &str, content: Content) -> Result<Preview, String> {
    Ok(coxswain_plugin::preview(
        title,
        format!("{title} text"),
        content,
    ))
}

impl Reader for Sample {
    fn read_file(kind: String) -> Result<Preview, String> {
        let mut bytes = Vec::new();
        File::input()
            .read_to_end(&mut bytes)
            .map_err(|e| e.to_string())?;
        let text = String::from_utf8(bytes).map_err(|_| "not UTF-8".to_string())?;
        let mut lines = text.lines();
        let first = lines.next().unwrap_or("");
        let what = first.strip_prefix("SAMPLE1 ").ok_or("not a sample file")?;
        match what {
            "table" => {
                let mut rows = lines.map(|l| l.split('\t').map(String::from).collect::<Vec<_>>());
                let mut table = TableBuilder::new(rows.next().unwrap_or_default());
                for r in rows {
                    table.push(r);
                }
                preview(&kind, table.finish())
            }
            "text" => preview(
                "text",
                coxswain_plugin::text(lines.collect::<Vec<_>>().join("\n")),
            ),
            "tree" => {
                let mut tree = TreeBuilder::new();
                tree.push(0, "root", "");
                tree.push(1, "leaf", "1 KiB");
                preview("tree", tree.finish())
            }
            // A PNG of 2 by 2 pixels: red, green, blue, white.
            "picture" => preview(
                "picture",
                coxswain_plugin::picture(PictureFormat::Png, vec![137, 80, 78, 71, 13, 10, 26, 10, 0, 0, 0, 13, 73, 72, 68, 82, 0, 0, 0, 2, 0, 0, 0, 2, 8, 2, 0, 0, 0, 253, 212, 154, 115, 0, 0, 0, 20, 73, 68, 65, 84, 120, 156, 99, 248, 207, 192, 192, 0, 194, 12, 255, 255, 255, 255, 15, 0, 31, 238, 5, 251, 176, 184, 151, 201, 0, 0, 0, 0, 73, 69, 78, 68, 174, 66, 96, 130], "four squares")?,
            ),
            // An SVG, which the host refuses for now.
            "svg" => preview(
                "svg",
                coxswain_plugin::picture(
                    PictureFormat::Svg,
                    b"<svg xmlns=\"http://www.w3.org/2000/svg\"/>".to_vec(),
                    "nothing",
                )?,
            ),
            "game" => {
                let board = |squares: Vec<u8>| Board {
                    files: 2,
                    ranks: 1,
                    squares,
                };
                let mut game = GameBuilder::new(vec!["wK".into()], board(vec![1, 0]))?;
                game.field("White", "A");
                game.push("a1-b1", board(vec![0, 1]))?;
                preview("game", game.finish())
            }
            "full-table" => {
                let mut table = TableBuilder::new(vec!["c".into(); 300]);
                // A cell past 64 KiB, then rows of 256 kept cells that pass 16 MiB before 1,000 rows.
                table.push(vec!["x".repeat(70 * 1024)]);
                for _ in 0..1500 {
                    table.push(vec!["x".repeat(70); 300]);
                }
                preview("full", table.finish())
            }
            "full-tree" => {
                let mut tree = TreeBuilder::new();
                // Labels and details past 4 KiB, deeper than allowed, past 32 MiB in all.
                for i in 0..10_000u32 {
                    tree.push(i % 300, "x".repeat(5000), "y".repeat(5000));
                }
                preview("full", tree.finish())
            }
            "error" => Err("cannot\nread \u{202E}this".into()),
            "loop" => {
                let mut n = 0u64;
                loop {
                    n = std::hint::black_box(n.wrapping_add(1));
                }
            }
            "grow" => {
                let mut keep: Vec<Vec<u8>> = Vec::new();
                loop {
                    keep.push(std::hint::black_box(vec![1u8; 1024 * 1024]));
                }
            }
            "panic" => panic!("on purpose"),
            "deep" => Err(format!("{}", deep(std::hint::black_box(1)))),
            // Past the 64 MiB a result may hold: wide cells, many tiny rows, one long text.
            "wide" => preview(
                "wide",
                Content::Table(Table {
                    columns: vec!["c".into(); 100],
                    rows: vec![vec!["x".repeat(700); 100]; 1000],
                    total: None,
                }),
            ),
            "tiny" => preview(
                "tiny",
                Content::Table(Table {
                    columns: vec!["c".into()],
                    rows: vec![vec![String::new()]; 2_000_000],
                    total: None,
                }),
            ),
            "long" => preview("long", Content::Text("x".repeat(70 * 1024 * 1024))),
            "rows" => preview(
                "rows",
                Content::Table(Table {
                    columns: vec!["n".into()],
                    rows: (0..1001).map(|i| vec![i.to_string()]).collect(),
                    total: None,
                }),
            ),
            "far" => {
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
                preview("far", Content::Text(report))
            }
            "huge" => {
                let got = host::read(0, 0, 2 * 1024 * 1024);
                preview("huge", Content::Text(format!("{:?}", got.map(|b| b.len()))))
            }
            other => Err(format!("unknown sample: {other}")),
        }
    }
}

coxswain_plugin::export!(Sample);
