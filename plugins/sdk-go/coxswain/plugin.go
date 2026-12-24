package coxswain

import (
	"errors"

	"github.com/mwo-dk/coxswain/plugins/sdk-go/gen/coxswain/preview/types"
	"go.bytecodealliance.org/cm"
)

// Plugin is one session on a file, alive while its preview is open. Coxswain calls the opener
// given to [Export] when the preview opens (and again, with the last view's State, when it
// reopens a session it stopped while idle), then View for what to draw, and each user event with
// Event. An error is a short message for the user (at most 1 KiB is shown); the session goes on.
//
// Embed [Base] and write only the methods the plugin needs.
type Plugin interface {
	// View is the view now. Called after the open and after each event answered with [ReplyView].
	View() View

	// Event is a user event: by default nothing changes.
	Event(Event) (Reply, error)

	// Fetch is part of a large block the view named (its id and revision): what is on screen. A
	// revision the block no longer has is answered with errors.New("stale").
	Fetch(block, revision uint32, want Want) (Chunk, error)

	// Text is text for Find and Ask from cursor (0 at the start), at most 1 MiB a call: the text
	// and the next cursor, nil at the end. By default none.
	Text(cursor uint64) (string, *uint64, error)

	// Proposed is the bytes of the last proposal from offset, at most length (only for a plugin
	// whose manifest says edits = true).
	Proposed(offset uint64, length uint32) ([]byte, error)

	// Decided is what the user decided about the last proposal.
	Decided(saved bool) (Reply, error)
}

// Kinder is a [Plugin] that chooses its kind of view: one of offer.Kinds and of the manifest's
// kinds. Without it the view is blocks.
type Kinder interface {
	Kind(Offer) Kind
}

// Parallel is what a plugin also implements to have Find and Ask read a large file on several
// threads: Coxswain calls Split once, then Work on each chunk, a few at a time, each in a sealed
// instance of its own (its own memory: nothing kept in a package variable is seen by the others),
// and joins the chunks' texts in their order. Give it to [ExportParallel]. Without it, or when
// Split gives fewer than two chunks, the text comes from [Plugin.Text].
type Parallel interface {
	// Split is file 0 ([Input]) cut into at most parts chunks: at least a byte each, in order,
	// not overlapping, within the file.
	Split(kind string, parts uint32) ([]Part, error)

	// Work is the text of the chunk at offset, length bytes long, from cursor (0 at the chunk's
	// start), at most 1 MiB a call: the text and the next cursor, nil at the chunk's end.
	Work(kind string, offset, length, cursor uint64) (string, *uint64, error)
}

// Part is a chunk of file 0: where it starts and how long it is, in bytes.
type Part struct{ Offset, Length uint64 }

// Switcher is a [Plugin] that changes its kind of view while its preview is open. Switch is asked
// after each event answered with [ReplyView]: the other kind the app offered ([KindWeb] to
// [KindBlocks], or back), and ok true; Coxswain is then sent [Plugin.View] as the new kind's view.
// Refused, the view kept, for the kind shown or one not in the offer's Kinds or the manifest's:
// change the plugin's own kind only to one the offer holds. Without it the kind stays. The world
// must include coxswain:preview/switcher (the SDK's own does).
type Switcher interface {
	Switch() (kind Kind, ok bool)
}

// Base gives a [Plugin] its default methods: embed it, and write View and what else is needed.
type Base struct{}

func (Base) View() View                 { return View{} }
func (Base) Event(Event) (Reply, error) { return ReplySame(), nil }
func (Base) Fetch(uint32, uint32, Want) (Chunk, error) {
	return Chunk{}, errors.New("nothing to fetch")
}
func (Base) Text(uint64) (string, *uint64, error)    { return "", nil, nil }
func (Base) Proposed(uint64, uint32) ([]byte, error) { return nil, errors.New("nothing proposed") }
func (Base) Decided(bool) (Reply, error)             { return ReplySame(), nil }

// Reply is the answer to an event: the next view, taken from [Plugin.View], or something else.
type Reply struct {
	kind     replyKind
	proposal Proposal
	text     string
}

type replyKind uint8

const (
	replySame replyKind = iota // the zero Reply: nothing changed
	replyView
	replyPropose
	replyPickFile
	replyMessage
)

// ReplySame says nothing changed.
func ReplySame() Reply { return Reply{} }

// ReplyView says the view changed: Coxswain is sent [Plugin.View].
func ReplyView() Reply { return Reply{kind: replyView} }

// ReplyPropose proposes a change to file 0, which Coxswain shows, asks about and saves.
func ReplyPropose(p Proposal) Reply { return Reply{kind: replyPropose, proposal: p} }

// ReplyPickFile asks the user for another file, with this prompt.
func ReplyPickFile(prompt string) Reply { return Reply{kind: replyPickFile, text: prompt} }

// ReplyMessage sends a message to the sealed web view.
func ReplyMessage(m string) Reply { return Reply{kind: replyMessage, text: m} }

// next makes the contract's answer; view is asked for only when the reply needs it.
func (r Reply) next(view func() View) Next {
	switch r.kind {
	case replyView:
		return types.NextView(view())
	case replyPropose:
		r.proposal.Summary = Clip(r.proposal.Summary, MaxName)
		return types.NextPropose(r.proposal)
	case replyPickFile:
		return types.NextPickFile(Clip(r.text, MaxName))
	case replyMessage:
		return types.NextReply(Clip(r.text, MaxMessage))
	}
	return types.NextSame()
}

// terminalOffer is what OpenText hands the opener: as for a preview in the terminal app.
func terminalOffer() Offer {
	return Offer{App: AppTerminal, Kinds: cm.ToList([]Kind{KindBlocks}), Language: "en", Width: 80, Height: 24}
}

// kindOf is the plugin's kind of view.
func kindOf(p Plugin, offer Offer) Kind {
	if k, ok := p.(Kinder); ok {
		return k.Kind(offer)
	}
	return KindBlocks
}
