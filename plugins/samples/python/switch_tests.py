"""Only for Coxswain's own tests, under the read `switch-tests`, which plugin.toml does not name:
no installed copy of the sample ever runs it. Leave it out of a plugin of your own. It counts the
views Coxswain asks for after a switch, in the table's status (a press of `count` draws it), and
answers a switch wrongly on purpose: the press `no-view` with no view at all, the message
`blocks-with-web` with blocks that hold a web block. Coxswain must refuse both."""

from coxswain_plugin import *

WEB = 4


def with_switch_tests(table):
    """The sample's class `table`, with the above."""

    class SwitchTests(table):
        switched = 0
        answer = None

        def event(self, event):
            self.answer = None
            match event:
                case Event_Press(value=("count", _)):
                    super().event(event)
                    return Reply.VIEW
                case Event_Press(value=("no-view", _)):
                    self.answer = "no view"
                    return super().event(Event_Press(("web", None)))
                case Event_Message(value="blocks-with-web"):
                    self.answer = "web in blocks"
                    return super().event(Event_Message("blocks"))
            return super().event(event)

        def view(self):
            answer = None
            if self.asked is not None:
                # The view Coxswain asks for after taking a switch.
                self.switched += 1
                answer, self.answer = self.answer, None
            v = super().view()
            if answer == "no view":
                return answer
            if answer == "web in blocks":
                b = ViewBuilder("CSV")
                root = b.block(1, 0, split(False))
                b.child(root, "", 2, 0, note("blocks"))
                b.child(root, "", WEB, 0, Block_Web(WebBlock("index.html", [])))
                return b.finish()
            if not self.web:
                v.status += f", switched {self.switched} times"
            return v

    return SwitchTests
