# coxswain-plugin

Write a [Coxswain](https://github.com/mwo-dk/coxswain) plugin in Rust. A plugin reads a file format
Coxswain does not read itself and hands back a typed preview (text, a table, a tree, a picture or a
board game). It runs as a sealed WebAssembly component: it gets the file it is asked about,
read-only, and nothing else.

This crate holds the contract's bindings, `File` (the file handed in, with `Read` and `Seek`) and
builders that keep within the host's limits. It is released with Coxswain, in step with its
version. Before the contract is 1.0 it can change between Coxswain's minors, so `~` keeps a plugin
on the minor it was tested with.

```toml
[lib]
crate-type = ["cdylib"]

[dependencies]
coxswain-plugin = "~2.39"
```

```rust
use coxswain_plugin::{File, Preview, Reader, TableBuilder, preview};
use std::io::{BufRead, BufReader};

struct Csv;

impl Reader for Csv {
    fn read_file(_kind: String) -> Result<Preview, String> {
        let mut lines = BufReader::new(File::input()).lines();
        let header = lines.next().ok_or("an empty file")?.map_err(|e| e.to_string())?;
        let mut table = TableBuilder::new(header.split(',').map(String::from).collect());
        for line in lines {
            let line = line.map_err(|e| e.to_string())?;
            table.push(line.split(',').map(String::from).collect());
        }
        Ok(preview("CSV", "", table.finish()))
    }
}

coxswain_plugin::export!(Csv);
```

The walk-through, from the crate to a tested and installed plugin, is in the
[plugin documentation](https://github.com/mwo-dk/coxswain/tree/master/docs/plugins), starting with
[A first plugin in Rust](https://github.com/mwo-dk/coxswain/blob/master/docs/plugins/first-plugin-rust.md).
The API is on [docs.rs](https://docs.rs/coxswain-plugin).

## Licence

MIT.
