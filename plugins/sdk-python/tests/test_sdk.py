"""The helpers against the limits, natively, on the bindings bind.sh makes (the host's own check
runs in coxswain-core's tests, on the Python sample built with them). Run from plugins/sdk-python:

    PYTHONPATH="$(./bind.sh):." python3 -m unittest discover tests
"""

import pathlib
import re
import unittest

import coxswain_plugin as c
from coxswain_plugin import limits


class Limits(unittest.TestCase):
    def test_the_limits_are_coxswains(self):
        rs = pathlib.Path(__file__).parents[3] / "crates/coxswain-core/src/plugins/limits.rs"
        theirs = {}
        for name, expr in re.findall(r"pub const (\w+): \w+ = ([^;]+);", rs.read_text()):
            # The repository's own file: constant expressions of numbers and earlier names.
            theirs[name] = eval(expr, {}, dict(theirs))
        ours = {k: v for k, v in vars(limits).items() if k.isupper()}
        self.assertEqual(ours, theirs)


class Helpers(unittest.TestCase):
    def test_clip_cuts_at_a_character(self):
        self.assertEqual(c.clip("abc", 5), "abc")
        self.assertEqual(c.clip("aéb", 2), "a")
        self.assertEqual(c.clip("aéb", 3), "aé")
        self.assertEqual(len(c.clip("é" * 1000, 1001).encode()), 1000)

    def test_a_note_splits_lines_as_in_every_sdk(self):
        lines = lambda t: [l[0].text for l in c.note(t).value]
        self.assertEqual(lines(""), [])
        self.assertEqual(lines("a\r\nb\n"), ["a", "b"])
        self.assertEqual(lines("a\n\n"), ["a", ""])
        self.assertEqual(lines("\n"), [""])
        self.assertEqual(lines("a\rb"), ["a\rb"])

    def test_containers_nest_at_most_max_depth_deep(self):
        v = c.ViewBuilder("t")
        at = v.block(1, 0, c.split(True))
        for i in range(limits.MAX_DEPTH):
            at = v.child(at, "", 10 + i, 0, c.split(True))
            self.assertIsNotNone(at)
        self.assertIsNone(v.child(at, "", 99, 0, c.note("x")))

    def test_a_note_keeps_within_64_kib(self):
        self.assertEqual(len(c.note("x\n" * 100_000).value), limits.MAX_LIST)
        self.assertEqual(len(c.note("y" * 100_000).value[0][0].text), limits.MAX_SPAN)
        self.assertEqual(len(c.note("").value), 0)
        self.assertEqual([l[0].text for l in c.note("a\r\nb\n").value], ["a", "b"])

    def test_children_are_later_and_shares_add_up(self):
        v = c.ViewBuilder("t")
        root = v.block(1, 0, c.split(True))
        for i in range(2, 5):
            v.child(root, "", i, 0, c.note("a"))
        at = v.child(root, "", 5, 0, c.tabs())
        v.child(at, "First", 6, 0, c.note("b"))
        for i in range(7, 20):
            v.child(root, "", i, 0, c.note("c"))
        self.assertIsNone(v.child(root, "", 20, 0, c.note("full")))
        self.assertIsNone(v.child(1, "", 21, 0, c.note("no container")))
        view = v.finish()
        self.assertEqual(len(view.blocks), 1 + limits.MAX_SPLIT + 1)
        s = view.blocks[0].block.value
        self.assertEqual(len(s.children), limits.MAX_SPLIT)
        self.assertEqual(sum(s.shares), 100)
        t = view.blocks[4].block.value
        self.assertEqual((t.children, t.labels), ([5], ["First"]))

    def test_a_row_has_one_cell_a_column(self):
        self.assertEqual(len(c.row_of(["a"], 3)), 3)
        self.assertEqual(len(c.row_of(["a", "b", "c"], 2)), 2)

    def test_texts_are_cut_to_their_limits(self):
        self.assertEqual(len(c.button("i" * 5000, "label").id), limits.MAX_NAME)
        self.assertEqual(len(c.link("x", "y" * 5000).link), limits.MAX_LINK)
        self.assertEqual(len(c.fields((str(i), "v") for i in range(300)).value), limits.MAX_LIST)
        self.assertEqual(len(c.tree(["c"] * 40, 1).value.columns), limits.MAX_TREE_COLUMNS)
        self.assertEqual(len(c.ViewBuilder("t" * 300).finish().title), limits.MAX_TITLE)
        self.assertEqual(c.ViewBuilder("t").state(b"x" * (limits.MAX_STATE + 1)).finish().state, b"")

    def test_no_button_passes_for_the_apps_own(self):
        for bad in ["", "app:open"]:
            with self.assertRaises(ValueError):
                c.button(bad, "x")

    def test_an_exception_is_a_short_message(self):
        self.assertEqual(c._err(ValueError("stale")).value, "stale")
        self.assertEqual(c._err(KeyError("k")).value, "KeyError: 'k'")
        self.assertEqual(len(c._err(ValueError("x" * 5000)).value), limits.MAX_ERROR)


if __name__ == "__main__":
    unittest.main()


class Mistakes(unittest.TestCase):
    def test_a_bad_whence_is_a_value_error(self):
        with self.assertRaises(ValueError):
            c.File(0, 10).seek(0, 7)

    def test_a_message_to_the_web_view_is_cut_to_its_limit(self):
        r = c.Reply.message("x" * (limits.MAX_MESSAGE + 10))
        self.assertEqual(len(r.next.value), limits.MAX_MESSAGE)

