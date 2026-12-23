# coxswain-plugin (JavaScript)

Write a [Coxswain](https://github.com/mwo-dk/coxswain) plugin in JavaScript. A plugin previews a
file format Coxswain does not read itself: it answers with a view of building blocks Coxswain
draws in both apps (notes, fields, text, tables, trees, pictures, grids, buttons), and each thing
the user does is an event it answers with the next view. It runs as a sealed WebAssembly
component, made by `jco componentize`: it gets the files it is handed, read-only, and nothing else.

This package holds the contract's types (generated from `wit/preview.wit` by `jco guest-types`,
in `types/`), the `Plugin` class a plugin extends, `exportPlugin` that makes it the component's
export, `File` (a file handed in), and builders that keep within the host's limits. It is released
with Coxswain, in step with its version; before the contract is 1.0 it can change between
Coxswain's minors.

```js
import { File, Plugin, ViewBuilder, exportPlugin, note } from "coxswain-plugin";

class Words extends Plugin {
  static open() {
    return new Words(File.input().text(64 * 1024));
  }
  constructor(text) {
    super();
    this.words = text.split(/\s+/).filter(Boolean).length;
  }
  view() {
    const v = new ViewBuilder("Words");
    v.block(1, 0, note(`${this.words} words`));
    return v.finish();
  }
}

export const preview = exportPlugin(Words);
```

The walk-through, from an empty folder to a tested and installed plugin, is
[A first plugin in JavaScript](https://github.com/mwo-dk/coxswain/blob/master/docs/plugins/first-plugin-javascript.md);
a whole sample is `plugins/samples/js/` in the repository. To have Find and Ask read a large file
on several threads, extend `Parallel`, export `parallel = exportParallel(...)` and build against
the world `previewer-threads` of `wit/` (`wit/world.wit`).

`npm run bind` makes `wit/`, `types/` and `src/limits.js` from Coxswain's own contract and limits
(in a clone of the repository); `npm test` tests the builders.

## Licence

MIT.
