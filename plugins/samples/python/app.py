"""A Coxswain plugin in Python, built with componentize-py: it previews CSV and TSV files (a first
line of column names, then rows) as a table whose rows Coxswain fetches as the user scrolls. A
Reverse button turns the rows round, under a new revision, so Coxswain fetches them again. It also
implements `Parallel`: Find and Ask read a large file on several threads, a chunk of whole lines each
(a quoted cell with a line break in it is split in two: kept short for the sample)."""

import csv
import io

from coxswain_plugin import *

TABLE, BUTTONS = 2, 3


class Table(Plugin):
    def __init__(self, columns, rows, reversed=False):
        self.columns = columns
        self.rows = rows
        self.reversed = reversed
        self.switch_to = None

    @classmethod
    def open(cls, kind, offer, state):
        f = io.TextIOWrapper(io.BufferedReader(File.input()), encoding="utf-8", errors="replace", newline="")
        rows = list(csv.reader(f, delimiter="\t" if kind == "tsv" else ","))
        if not rows:
            raise ValueError("an empty file")
        return cls(rows[0], rows[1:], state == b"reversed")

    def view(self):
        v = ViewBuilder("CSV")
        root = v.block(1, 0, split(False))
        # The revision says which way round the rows are: a new one drops what was fetched.
        v.child(root, "", TABLE, int(self.reversed), table(self.columns, len(self.rows)))
        v.child(root, "", BUTTONS, 0, buttons(button("reverse", "Reverse", key="r"), button("web", "Web view")))
        v.status(f"{len(self.rows)} rows" + (", reversed" if self.reversed else ""))
        v.state(b"reversed" if self.reversed else b"")
        return v.finish()

    def event(self, event):
        match event:
            case Event_Press(value=("reverse", _)):
                self.reversed = not self.reversed
                return Reply.VIEW
            case Event_Press(value=("web", _)):
                # Asks to switch to the web view: this plugin has none, so Coxswain refuses it and
                # keeps the table (a sample of `switch`, which a plugin with both kinds answers).
                self.switch_to = Kind.WEB
                return Reply.VIEW
        return Reply.SAME

    def switch(self):
        k, self.switch_to = self.switch_to, None
        return k

    def fetch(self, block, revision, want):
        if block != TABLE or not isinstance(want, Want_Rows):
            raise ValueError("nothing to fetch")
        if revision != int(self.reversed):
            raise ValueError("stale")
        rows = self.rows[::-1] if self.reversed else self.rows
        r = want.value
        got = rows[r.start : min(r.end, r.start + limits.MAX_FETCH_ROWS)]
        return chunk(Got_Rows([row_of(row, len(self.columns)) for row in got]))

    def text(self, cursor):
        # Rows from `cursor` on, as lines, up to 1 MiB a call.
        out, size = [], 0
        for i in range(cursor, len(self.rows)):
            line = "\t".join(self.rows[i]) + "\n"
            size += len(line.encode())
            if out and size > limits.MAX_CHUNK:
                return "".join(out), i
            out.append(line)
        return "".join(out), None


export(Table)


class Lines(Parallel):
    """Text for Find and Ask on threads: file 0 cut after line ends, each chunk's lines as rows."""

    @classmethod
    def split(cls, kind, parts):
        f = File.input()
        cuts = [0]
        for i in range(1, parts):
            at = max(f.size * i // parts, cuts[-1])
            # On to the end of the line the cut falls in.
            while at < f.size:
                got = f.read_at(at, 4096)
                end = got.find(b"\n")
                if end >= 0 or not got:
                    at += end + 1 if end >= 0 else len(got)
                    break
                at += len(got)
            if cuts[-1] < at < f.size:
                cuts.append(at)
        cuts.append(f.size)
        return [(a, b - a) for a, b in zip(cuts, cuts[1:]) if b > a]

    @classmethod
    def work(cls, kind, offset, length, cursor):
        # The chunk from `cursor` on, up to 256 KiB a call, cut after its last line end.
        want = min(length - cursor, 256 * 1024)
        data = File.input().read_at(offset + cursor, want)
        if cursor + want < length and b"\n" in data:
            data = data[: data.rindex(b"\n") + 1]
        rows = csv.reader(io.StringIO(data.decode("utf-8", "replace"), newline=""), delimiter="\t" if kind == "tsv" else ",")
        text = "".join("\t".join(row) + "\n" for row in rows)
        end = cursor + len(data)
        return text, (end if end < length and data else None)


export_parallel(Lines)
