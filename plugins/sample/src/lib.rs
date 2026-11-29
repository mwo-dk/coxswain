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

wit_bindgen::generate!({ world: "plugin", path: "../../crates/coxswain-core/wit" });

use coxswain::plugin::host;
use coxswain::plugin::types::{
    Board, Content, Field, Game, Picture, PictureFormat, Preview, Table, TreeNode,
};

struct Sample;

/// Recursion without end, each frame kept by the addition after the call.
#[allow(unconditional_recursion)]
fn deep(n: u64) -> u64 {
    std::hint::black_box(deep(n + 1)) + n
}

/// File 0, whole, in reads of 64 KiB.
fn whole() -> Vec<u8> {
    let size = host::size(0).unwrap_or(0);
    let mut out = Vec::new();
    while (out.len() as u64) < size {
        match host::read(0, out.len() as u64, 64 * 1024) {
            Some(b) if !b.is_empty() => out.extend_from_slice(&b),
            _ => break,
        }
    }
    out
}

fn preview(title: &str, content: Content) -> Result<Preview, String> {
    Ok(Preview {
        title: title.into(),
        text: format!("{title} text"),
        content,
    })
}

impl exports::coxswain::plugin::reader::Guest for Sample {
    fn read_file(kind: String) -> Result<Preview, String> {
        let bytes = whole();
        let text = String::from_utf8(bytes).map_err(|_| "not UTF-8".to_string())?;
        let mut lines = text.lines();
        let first = lines.next().unwrap_or("");
        let what = first.strip_prefix("SAMPLE1 ").ok_or("not a sample file")?;
        match what {
            "table" => {
                let mut rows = lines.map(|l| l.split('\t').map(String::from).collect::<Vec<_>>());
                let columns = rows.next().unwrap_or_default();
                let rows: Vec<_> = rows.collect();
                let total = Some(rows.len() as u64);
                preview(
                    &kind,
                    Content::Table(Table {
                        columns,
                        rows,
                        total,
                    }),
                )
            }
            "text" => preview("text", Content::Text(lines.collect::<Vec<_>>().join("\n"))),
            "tree" => preview(
                "tree",
                Content::Tree(vec![
                    TreeNode {
                        depth: 0,
                        label: "root".into(),
                        detail: String::new(),
                    },
                    TreeNode {
                        depth: 1,
                        label: "leaf".into(),
                        detail: "1 KiB".into(),
                    },
                ]),
            ),
            "picture" => preview(
                "picture",
                Content::Picture(Picture {
                    format: PictureFormat::Svg,
                    data: b"<svg xmlns=\"http://www.w3.org/2000/svg\"/>".to_vec(),
                    alt: "nothing".into(),
                }),
            ),
            "game" => preview(
                "game",
                Content::Game(Game {
                    fields: vec![Field {
                        name: "White".into(),
                        value: "A".into(),
                    }],
                    pieces: vec!["wK".into()],
                    moves: vec!["a1-b1".into()],
                    positions: vec![
                        Board {
                            files: 2,
                            ranks: 1,
                            squares: vec![1, 0],
                        },
                        Board {
                            files: 2,
                            ranks: 1,
                            squares: vec![0, 1],
                        },
                    ],
                }),
            ),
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

export!(Sample);
