package coxswain

import (
	"github.com/mwo-dk/coxswain/plugins/sdk-go/gen/coxswain/preview/types"
	"go.bytecodealliance.org/cm"
)

// The contract's types, under the SDK's name, so a plugin imports one package. Anything not
// listed is in the generated package gen/coxswain/preview/types.
type (
	App      = types.App
	Block    = types.Block
	Button   = types.Button
	Change   = types.Change
	Chunk    = types.Chunk
	Count    = types.Count
	Event    = types.Event
	Field    = types.Field
	Got      = types.Got
	Kind     = types.Kind
	Line     = types.Line
	Marked   = types.Marked
	Next     = types.Next
	Node     = types.Node
	Offer    = types.Offer
	Placed   = types.Placed
	Proposal = types.Proposal
	Range    = types.Range
	Role     = types.Role
	Span     = types.Span
	Target   = types.Target
	View     = types.View
	Want     = types.Want
)

// The kinds of view and the roles of a span.
const (
	KindBlocks = types.KindBlocks
	KindWeb    = types.KindWeb

	RolePlain = types.RolePlain
	RoleLink  = types.RoleLink

	AppTerminal = types.AppTerminal
	AppDesktop  = types.AppDesktop
)

// CountExact is a count that is the whole number; CountAtLeast one that may grow.
func CountExact(n uint64) Count   { return types.CountExact(n) }
func CountAtLeast(n uint64) Count { return types.CountAtLeast(n) }

// GotLines, GotRows, GotNodes, GotTile, GotPage and GotHits make a fetch's answer.
func GotLines(l []Line) Got { return types.GotLines(cm.ToList(l)) }
func GotRows(rows [][]Line) Got {
	r := make([]cm.List[Line], len(rows))
	for i, row := range rows {
		r[i] = cm.ToList(row)
	}
	return types.GotRows(cm.ToList(r))
}
func GotNodes(n []Node) Got  { return types.GotNodes(cm.ToList(n)) }
func GotTile(b []byte) Got   { return types.GotTile(cm.ToList(b)) }
func GotPage(v View) Got     { return types.GotPage(v) }
func GotHits(h []uint64) Got { return types.GotHits(cm.ToList(h)) }

// Chunk is a fetch's answer without marks.
func MakeChunk(got Got) Chunk { return Chunk{Got: got} }
