[← README](../../README.md) · [Docs index](../README.md)

# Plugins

> **A preview, in no release yet.** The design records what was decided in
> [#863](https://github.com/mwo-dk/coxswain/issues/863). The first pieces are built, behind the
> cargo feature `plugins`, which no release turns on yet
> ([#1206](https://github.com/mwo-dk/coxswain/issues/1206)): a terminal app built with
> `--features plugins` installs and tests plugins, and both apps built that way have Settings →
> Plugins and preview files through the plugins installed.

A plugin teaches Coxswain a file format it does not know: it reads the file and shows it, in both
apps, and hands Coxswain the text for Find and Ask. A plugin is sealed by default: it sees only the
file it was handed, never a path, a folder or the network.

| Page | What it covers |
|---|---|
| [The plugin design](design.md) | What a plugin is (a sealed WebAssembly component, or a separate program, with one contract), what it may read, its UI in each app, theming, threads, trusted programs and services, installing, file types, search and caches, games moving to bragd's plugin, SDKs and tools, the list of plugins, open points, worked examples for users and a minimal plugin in every planned language |
| [A first plugin in Rust](first-plugin-rust.md) | For authors, a preview: a CSV reader in fifteen minutes with the Rust SDK (`coxswain-plugin`): the crate, the reader, building the component for `wasm32-unknown-unknown`, the manifest, `--plugin test`, install; what the SDK gives |
| [The manifest, plugin.toml](manifest.md) | Every field of `[plugin]` and `[[reads]]`, what each refusal means, the texts that are refused anywhere, how a file finds its plugin |
| [The contract, plugin.wit](contract.md) | The interfaces and worlds, files by number, the preview's kinds, every limit, versions, split/work/merge (a draft), the whole `.wit` word for word |
| [Interactive previews, one contract](interactive.md) | A design for 2.41.0 (#1325), not built: today's 31 built-in previews, the draft `preview.wit` and its Rust trait, two kinds of view (blocks and a sealed web view), building blocks fetched on demand, events and pick and ask, sessions and caps, proposed edits, games on the grid with bragd's rules, engines outside, the speed gate, the migration's issues and order |
| [The security model](security.md) | What a plugin can reach and cannot, the limits on every call, how results are checked, installing as a boundary, what is not covered yet |
| [Installing and testing a plugin](install-and-test.md) | A build with `--features plugins`; `coxswain --plugin install`, `list`, `remove` and `test`: what is checked before installing, a package as a folder or one `.zip`, the folder, a plugin run on files with every result and the fuel and memory it used |
| [Plugins in the apps](using.md) | Settings → Plugins in both apps, a preview: the installed plugins and their parts, Install from file (a folder or a .zip), Remove, which plugin shows which type of file, `[plugins]` in config.toml |

Related issues: the spike [#1024](https://github.com/mwo-dk/coxswain/issues/1024), game readers
shared with bragd [#862](https://github.com/mwo-dk/coxswain/issues/862) (replaced by the game
plugin, below), and removable disks [#1010](https://github.com/mwo-dk/coxswain/issues/1010).

---
[← Previous: Windows on ARM](../systems/windows-arm.md) · [Next: The plugin design →](design.md)
