[← README](../../README.md) · [Docs index](../README.md)

# Plugins

> **A preview, in no release yet.** The design records what was decided in
> [#863](https://github.com/mwo-dk/coxswain/issues/863). The first pieces are built, behind the
> cargo feature `plugins`, which no release turns on yet
> ([#1206](https://github.com/mwo-dk/coxswain/issues/1206)): a terminal app built with
> `--features plugins` installs and tests plugins, and both apps built that way have Settings →
> Plugins and preview files through the plugins installed.

A plugin teaches Coxswain a file format it does not know: it opens a session on the file and
shows it in both apps, in the same building blocks as Coxswain's own previews (or its own web page
in the desktop app), answers what you do in it, and hands Coxswain the text for Find and Ask. It
speaks contract 0.2 (`preview.wit`); plugins built for 0.1 must be built again. A plugin is sealed by default: it sees only the
file it was handed, never a path, a folder or the network.

| Page | What it covers |
|---|---|
| [The plugin design](design.md) | What a plugin is (a sealed WebAssembly component, or later a separate program, with one contract), what it may read, what it shows (blocks in both apps, or a sealed web view in the desktop app) and the short history, theming, large files, trusted programs and services, installing, file types, search and caches, games moving to bragd, SDKs and tools, the list of plugins, open points, examples for users, what authors have today |
| [A first plugin in Rust](first-plugin-rust.md) | For authors, a preview: a CSV preview in fifteen minutes with the Rust SDK (`coxswain-plugin`): the crate, a session with a table fetched as it scrolls and its text for Find and Ask, building the component for `wasm32-unknown-unknown`, the manifest, `--plugin test`, install; what the SDK gives |
| [A first plugin in Python](first-plugin-python.md) | For authors, a preview: a CSV preview with the Python SDK (`coxswain_plugin` in `plugins/sdk-python`) and componentize-py: the session class, a table fetched by range and a Reverse button, building the component, the manifest, `--plugin test`, install; what the SDK gives |
| [A first plugin in JavaScript](first-plugin-javascript.md) | For authors, a preview: a CSV preview with the JavaScript SDK (`coxswain-plugin` in `plugins/sdk-js`): the package, the plugin (a table fetched by range, a Reverse button, text for Find and Ask), building the component with `jco componentize`, the manifest, `--plugin test`, install; what the SDK gives |
| [A first plugin in Go](first-plugin-go.md) | For authors, a preview: a CSV preview with the Go SDK (`plugins/sdk-go`) and TinyGo: the module, the session, building the component with `build.sh`, the manifest, `--plugin test`, install; what the SDK gives |
| [The manifest, plugin.toml](manifest.md) | Every field of `[plugin]` and `[[reads]]`, `contract = "0.2"`, the views a plugin gives (`kinds`) and whether it may propose changes (`edits`), the `web/` folder, what each refusal means, the texts that are refused anywhere, how a file finds its plugin |
| [The contract, preview.wit](contract.md) | Contract 0.2: files by number, a session and its calls, views and their blocks, fetching what is on screen, events and answers, proposed changes, text for Find and Ask, every limit and cap, what Coxswain checks, versions (0.1 is refused), the whole `.wit` word for word |
| [Separate programs](programs.md) | A plugin as a separate program (`kind = "program"`): the system's sandbox it runs in, trusting it in Settings → Plugins, how it is started (no shell, no environment, its own folder), the JSON lines it speaks (calls, file reads, answers), the values as JSON, its limits, what happens when it fails |
| [Interactive previews, one contract](interactive.md) | The design of #1325, being built: today's 33 previews, `preview.wit` and its Rust trait, two kinds of view (blocks and a sealed web view), building blocks fetched on demand, events and pick and ask, sessions and caps, proposed edits, games on the grid with bragd's rules, engines outside, the speed gate, the migration's issues and order |
| [The security model](security.md) | What a plugin can reach and cannot, the sealed WASI, the caps on every call and session, how answers are checked, what a web view can reach, installing as a boundary, compiled once and kept, what is not covered yet |
| [Installing and testing a plugin](install-and-test.md) | A build with `--features plugins`; `coxswain --plugin install`, `list`, `remove` and `test`: what is checked before installing, a package as a folder (with its `web/` folder) or one `.zip`, the folder, a plugin run on files with a session in each app, its first view, the first fetches, the text for Find and Ask, and the fuel and memory it used |
| [Plugins in the apps](using.md) | A file shown through a plugin in both apps (blocks in the preview pane, full screen on F3 in the terminal app, a web view in the desktop app), when a preview stops, Find and Ask, Settings → Plugins: the installed plugins with their views and changes to files, Install from file (a folder or a .zip), Remove, which plugin shows which type of file, `[plugins]` in config.toml |

Related issues: the spike [#1024](https://github.com/mwo-dk/coxswain/issues/1024), game readers
shared with bragd [#862](https://github.com/mwo-dk/coxswain/issues/862) (replaced by the game
plugin, below), and removable disks [#1010](https://github.com/mwo-dk/coxswain/issues/1010).

---
[← Previous: Windows on ARM](../systems/windows-arm.md) · [Next: The plugin design →](design.md)
