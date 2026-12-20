"""A Coxswain plugin in Python, built with componentize-py: it previews CSV and TSV files (a first
line of column names, then rows) as a table whose rows Coxswain fetches as the user scrolls. A
Reverse button turns the rows round, under a new revision, so Coxswain fetches them again."""

import csv
import io

from coxswain_plugin import *

TABLE, BUTTONS = 2, 3


class Table(Plugin):
    def __init__(self, columns, rows, reversed=False):
        self.columns = columns
        self.rows = rows
        self.reversed = reversed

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
        v.child(root, "", BUTTONS, 0, buttons(button("reverse", "Reverse", key="r")))
        v.status(f"{len(self.rows)} rows" + (", reversed" if self.reversed else ""))
        v.state(b"reversed" if self.reversed else b"")
        return v.finish()

    def event(self, event):
        match event:
            case Event_Press(value=("reverse", _)):
                self.reversed = not self.reversed
                return Reply.VIEW
        return Reply.SAME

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
