package main

// Only for Coxswain's own tests, under the read "switch-tests", which plugin.toml does not name: no
// installed copy of the sample ever runs it. Leave it out of a plugin of your own. It counts the
// views Coxswain asks for after a switch, in the table's status (a press of "count" draws it), and
// answers a switch wrongly on purpose: the press "no-view" with no answer at all (a panic), the
// message "blocks-with-web" with blocks that hold a web block. Coxswain must refuse both.

import (
	"fmt"

	"github.com/mwo-dk/coxswain/plugins/sdk-go/coxswain"
	"github.com/mwo-dk/coxswain/plugins/sdk-go/gen/coxswain/preview/types"
	"go.bytecodealliance.org/cm"
)

type switchTests struct {
	*session
	switched int
	answer   string
}

func (t *switchTests) Event(e coxswain.Event) (coxswain.Reply, error) {
	t.answer = ""
	if p := e.Press(); p != nil {
		switch p.F0 {
		case "count":
			t.session.Event(e)
			return coxswain.ReplyView(), nil
		case "no-view":
			t.answer = "no view"
			return t.session.Event(types.EventPress(cm.Tuple[string, cm.Option[string]]{F0: "web"}))
		}
	}
	if m := e.Message(); m != nil && *m == "blocks-with-web" {
		t.answer = "web in blocks"
		return t.session.Event(types.EventMessage("blocks"))
	}
	return t.session.Event(e)
}

func (t *switchTests) View() coxswain.View {
	answer := ""
	if t.asked != nil {
		// The view Coxswain asks for after taking a switch.
		t.switched++
		answer, t.answer = t.answer, ""
	}
	v := t.session.View()
	switch answer {
	case "no view":
		panic("no view")
	case "web in blocks":
		b := coxswain.NewViewBuilder("TSV")
		root := b.Block(1, 0, coxswain.Split(false))
		b.Child(root, "", 2, 0, coxswain.Note("blocks"))
		b.Child(root, "", 4, 0, webBlock(false))
		return b.Finish()
	}
	if !t.web {
		v.Status = fmt.Sprintf("switched %d times", t.switched)
	}
	return v
}
