"""A Coxswain plugin in Python, built with componentize-py: it previews CSV and TSV files (a first
line of column names, then rows) as a table whose rows Coxswain fetches as the user scrolls. A
Reverse button turns the rows round, under a new revision, so Coxswain fetches them again. Its Web
view button switches to a web view of the file (`web/`, in the desktop app), whose Table button
switches back. It also implements `Parallel`: Find and Ask read a large file on several threads, a
chunk of whole lines each (a quoted cell with a line break in it is split in two: kept short for
the sample)."""

import csv
import io

from coxswain_plugin import *

TABLE, BUTTONS, WEB = 2, 3, 4


class Table(Plugin):
    def __init__(self, columns, rows, reversed=False):
        self.columns = columns
        self.rows = rows
        self.reversed = reversed
        self.web = False
        # The kind the last event asked for, given once to `switch`; the kind `switch` gave, until
        # Coxswain takes it (by asking for its view) or the next event (it was refused).
        self.switch_to = self.asked = None
        self.switched = 0
        # For the host's tests: what the next switch answers instead of the new kind's view.
        self.answer = None

    @classmethod
    def open(cls, kind, offer, state):
        f = io.TextIOWrapper(io.BufferedReader(File.input()), encoding="utf-8", errors="replace", newline="")
        rows = list(csv.reader(f, delimiter="\t" if kind == "tsv" else ","))
        if not rows:
            raise ValueError("an empty file")
        return cls(rows[0], rows[1:], state == b"reversed")

    def view(self):
        answer = None
        if self.asked is not None:
            # Coxswain took the switch and asks for the new kind's view.
            self.web, self.asked, answer, self.answer = self.asked == Kind.WEB, None, self.answer, None
            self.switched += 1
            if answer == "no view":
                return answer  # no view: Coxswain ends the session
        v = ViewBuilder("CSV")
        if self.web:
            # File 0, all of it, served to the page.
            v.block(WEB, 0, Block_Web(WebBlock("index.html", [(0, Range(0, 2**64 - 1))])))
            return v.finish()
        root = v.block(1, 0, split(False))
        # The revision says which way round the rows are: a new one drops what was fetched.
        v.child(root, "", TABLE, int(self.reversed), table(self.columns, len(self.rows)))
        v.child(root, "", BUTTONS, 0, buttons(button("reverse", "Reverse", key="r"), button("web", "Web view")))
        if answer == "web in blocks":
            v.child(root, "", WEB, 0, Block_Web(WebBlock("index.html", [])))  # refused: web is a kind of its own
        v.status(f"{len(self.rows)} rows" + (", reversed" if self.reversed else "") + (f", switched {self.switched} times" if self.switched else ""))
        v.state(b"reversed" if self.reversed else b"")
        return v.finish()

    def event(self, event):
        self.asked = None
        match event:
            case Event_Press(value=("reverse", _)):
                self.reversed = not self.reversed
                return Reply.VIEW
            case Event_Press(value=("web", _)):
                # The web view, where the app offers it; the terminal app refuses the switch, and
                # the table stays.
                self.switch_to = Kind.WEB
                return Reply.VIEW
            case Event_Message(value="blocks"):
                # The page's Table button.
                self.switch_to = Kind.BLOCKS
                return Reply.VIEW
            # For the host's tests: a switch answered with no view, or with blocks holding a web block.
            case Event_Press(value=("no-view", _)):
                self.switch_to, self.answer = Kind.WEB, "no view"
                return Reply.VIEW
            case Event_Message(value="blocks-with-web"):
                self.switch_to, self.answer = Kind.BLOCKS, "web in blocks"
                return Reply.VIEW
        return Reply.SAME

    def switch(self):
        self.asked, self.switch_to = self.switch_to, None
        return self.asked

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
