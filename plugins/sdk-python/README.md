# coxswain-plugin (Python)

Write a [Coxswain](https://github.com/mwo-dk/coxswain) plugin in Python. A plugin previews a file
format Coxswain does not read itself: it answers with a view of building blocks Coxswain draws in
both apps (notes, fields, text, tables, trees, pictures, grids, buttons), and each thing the user
does is an event it answers with the next view. It runs as a sealed WebAssembly component, made by
[componentize-py](https://github.com/bytecodealliance/componentize-py): it gets the files it is
handed, read-only, and nothing else.

```
python3 -m venv .venv && . .venv/bin/activate
pip install coxswain-plugin componentize-py==0.26.0
```

This package, imported as `coxswain_plugin`, holds the `Plugin` class a plugin subclasses, `export`
that makes it the component's export, `File` (a file handed in), builders that keep within the
host's limits, and the contract (`wit/`), from which componentize-py makes the types while it
builds. It is released with Coxswain, in step with its version; before the contract is 1.0 it can
change between Coxswain's minors.

`app.py`:

```python
from coxswain_plugin import *


class Words(Plugin):
    def __init__(self, words):
        self.words = words

    @classmethod
    def open(cls, kind, offer, state):
        return cls(len(File.input().read(64 * 1024).split()))

    def view(self):
        v = ViewBuilder("Words")
        v.block(1, 0, note(f"{self.words} words"))
        return v.finish()


export(Words)
```

```
componentize-py -w previewer componentize app -o words.wasm
```

The walk-through, from an empty folder to a tested and installed plugin, is
[A first plugin in Python](https://github.com/mwo-dk/coxswain/blob/master/docs/plugins/first-plugin-python.md);
a whole sample is `plugins/samples/python/` in the repository. To have Find and Ask read a large
file on several threads, subclass `Parallel`, call `export_parallel(...)` and build with
`-w previewer-threads`.

The package works inside a component only: the modules it imports are made by componentize-py, so
`import coxswain_plugin` in your own Python fails. In a clone of the repository,
`plugins/sdk-python/bind.sh` makes them for an editor or for tests.

## Licence

MIT.
