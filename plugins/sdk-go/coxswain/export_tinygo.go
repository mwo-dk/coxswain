//go:build tinygo

package coxswain

import (
	"errors"

	"github.com/mwo-dk/coxswain/plugins/sdk-go/gen/coxswain/preview/host"
	"github.com/mwo-dk/coxswain/plugins/sdk-go/gen/coxswain/preview/parallel"
	"github.com/mwo-dk/coxswain/plugins/sdk-go/gen/coxswain/preview/preview"
	"github.com/mwo-dk/coxswain/plugins/sdk-go/gen/coxswain/preview/switching"
	"github.com/mwo-dk/coxswain/plugins/sdk-go/gen/coxswain/preview/types"
	"go.bytecodealliance.org/cm"
)

// OpenFile is file number, handed in by Coxswain; nil when the plugin was handed no such file.
func OpenFile(number uint32) *File {
	size := host.Size(types.File(number))
	if size.None() {
		return nil
	}
	return newFile(number, *size.Some(), func(offset uint64, length uint32) ([]byte, bool) {
		got := host.Read(types.File(number), offset, length)
		if got.None() {
			return nil, false
		}
		return got.Some().Slice(), true
	})
}

// Input is the file the plugin is asked to preview (file 0).
func Input() *File {
	if f := OpenFile(0); f != nil {
		return f
	}
	return newFile(0, 0, func(uint64, uint32) ([]byte, bool) { return nil, false })
}

// Opener makes a session: kind is the id of the manifest's [[reads]] entry the file matched, state
// the last view's state on a reopen (nil otherwise). The file is [Input].
type Opener func(kind string, offer Offer, state []byte) (Plugin, error)

var (
	sessions        = map[cm.Rep]Plugin{}
	nextRep  cm.Rep = 1
)

func keep(p Plugin) preview.Session {
	rep := nextRep
	nextRep++
	sessions[rep] = p
	return preview.SessionResourceNew(rep)
}

func failure(err error) preview.Error {
	return preview.Error(Clip(err.Error(), MaxError))
}

var errGone = errors.New("no such session")

// Export makes open the component's export. Call it from an init function.
func Export(open Opener) {
	type opened = cm.Result[preview.TupleSessionKindViewShape, cm.Tuple3[preview.Session, preview.Kind, preview.View], preview.Error]
	type answered = cm.Result[preview.NextShape, preview.Next, preview.Error]
	type fetched = cm.Result[preview.ChunkShape, preview.Chunk, preview.Error]
	type texted = cm.Result[preview.TupleStringOptionU64Shape, cm.Tuple[string, cm.Option[uint64]], preview.Error]
	type bytesResult = cm.Result[cm.List[uint8], cm.List[uint8], preview.Error]
	type textOpened = cm.Result[string, preview.Session, preview.Error]

	// answer makes a reply into the contract's answer.
	answer := func(p Plugin, r Reply, err error) answered {
		if err != nil {
			return cm.Err[answered](failure(err))
		}
		if sw, ok := p.(Switcher); ok && r.kind == replyView {
			if k, yes := sw.Switch(); yes {
				return cm.OK[answered](types.NextSwitch(k))
			}
		}
		return cm.OK[answered](r.next(p.View))
	}

	e := &preview.Exports.Session
	e.Open = func(kind string, offer preview.Offer, state cm.Option[cm.List[uint8]]) opened {
		var st []byte
		if s := state.Some(); s != nil {
			st = s.Slice()
		}
		p, err := open(kind, offer, st)
		if err != nil {
			return cm.Err[opened](failure(err))
		}
		return cm.OK[opened](cm.Tuple3[preview.Session, preview.Kind, preview.View]{F0: keep(p), F1: kindOf(p, offer), F2: p.View()})
	}
	e.OpenText = func(kind string) textOpened {
		p, err := open(kind, terminalOffer(), nil)
		if err != nil {
			return cm.Err[textOpened](failure(err))
		}
		return cm.OK[textOpened](keep(p))
	}
	switching.Exports.Switched = func(self cm.Rep, kind switching.Kind) cm.Result[switching.ViewShape, switching.View, switching.Error] {
		type viewed = cm.Result[switching.ViewShape, switching.View, switching.Error]
		p := sessions[self]
		if p == nil {
			return cm.Err[viewed](failure(errGone))
		}
		return cm.OK[viewed](p.View())
	}
	e.Destructor = func(self cm.Rep) { delete(sessions, self) }
	e.Event = func(self cm.Rep, event preview.Event) answered {
		p := sessions[self]
		if p == nil {
			return cm.Err[answered](failure(errGone))
		}
		r, err := p.Event(event)
		return answer(p, r, err)
	}
	e.Fetch = func(self cm.Rep, block, revision uint32, want preview.Want) fetched {
		p := sessions[self]
		if p == nil {
			return cm.Err[fetched](failure(errGone))
		}
		c, err := p.Fetch(block, revision, want)
		if err != nil {
			return cm.Err[fetched](failure(err))
		}
		return cm.OK[fetched](c)
	}
	e.Text = func(self cm.Rep, cursor uint64) texted {
		p := sessions[self]
		if p == nil {
			return cm.Err[texted](failure(errGone))
		}
		t, next, err := p.Text(cursor)
		if err != nil {
			return cm.Err[texted](failure(err))
		}
		n := cm.None[uint64]()
		if next != nil {
			n = cm.Some(*next)
		}
		// Never cut: what is cut would be lost from Find and Ask with the cursor moving on.
		if len(t) > MaxChunk {
			return cm.Err[texted](failure(errors.New("text of more than 1 MiB in one call: give it by cursor")))
		}
		return cm.OK[texted](cm.Tuple[string, cm.Option[uint64]]{F0: t, F1: n})
	}
	e.Proposed = func(self cm.Rep, offset uint64, length uint32) bytesResult {
		p := sessions[self]
		if p == nil {
			return cm.Err[bytesResult](failure(errGone))
		}
		b, err := p.Proposed(offset, min(length, MaxChunk))
		if err != nil {
			return cm.Err[bytesResult](failure(err))
		}
		return cm.OK[bytesResult](cm.ToList(b))
	}
	e.Decided = func(self cm.Rep, saved bool) answered {
		p := sessions[self]
		if p == nil {
			return cm.Err[answered](failure(errGone))
		}
		r, err := p.Decided(saved)
		return answer(p, r, err)
	}
}

// ExportParallel makes p the component's parallel export, beside [Export]'s: Find and Ask read a
// large file on several threads. Call it from an init function. A plugin that does not call it
// answers every Split with no chunks, so its text comes from [Plugin.Text].
func ExportParallel(p Parallel) {
	type split = cm.Result[cm.List[[2]uint64], cm.List[[2]uint64], string]
	type worked = cm.Result[parallel.TupleStringOptionU64Shape, cm.Tuple[string, cm.Option[uint64]], string]

	parallel.Exports.Split = func(kind string, parts uint32) split {
		rs, err := p.Split(kind, parts)
		if err != nil {
			return cm.Err[split](Clip(err.Error(), MaxError))
		}
		out := make([][2]uint64, 0, min(len(rs), int(parts)))
		for _, r := range rs[:min(len(rs), int(parts))] {
			out = append(out, [2]uint64{r.Offset, r.Length})
		}
		return cm.OK[split](cm.ToList(out))
	}
	parallel.Exports.Work = func(kind string, offset, length, cursor uint64) worked {
		t, next, err := p.Work(kind, offset, length, cursor)
		if err != nil {
			return cm.Err[worked](Clip(err.Error(), MaxError))
		}
		// Never cut, as for Text.
		if len(t) > MaxChunk {
			return cm.Err[worked](Clip("text of more than 1 MiB in one call: give it by cursor", MaxError))
		}
		n := cm.None[uint64]()
		if next != nil {
			n = cm.Some(*next)
		}
		return cm.OK[worked](cm.Tuple[string, cm.Option[uint64]]{F0: t, F1: n})
	}
}

func init() {
	// A plugin that does not export Parallel has no chunks: the host reads its text as before.
	parallel.Exports.Split = func(string, uint32) cm.Result[cm.List[[2]uint64], cm.List[[2]uint64], string] {
		return cm.OK[cm.Result[cm.List[[2]uint64], cm.List[[2]uint64], string]](cm.ToList([][2]uint64{}))
	}
	parallel.Exports.Work = func(string, uint64, uint64, uint64) cm.Result[parallel.TupleStringOptionU64Shape, cm.Tuple[string, cm.Option[uint64]], string] {
		return cm.Err[cm.Result[parallel.TupleStringOptionU64Shape, cm.Tuple[string, cm.Option[uint64]], string]]("no chunks")
	}
}
