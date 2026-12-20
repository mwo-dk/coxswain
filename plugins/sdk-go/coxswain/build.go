package coxswain

import (
	"strings"
	"unicode/utf8"

	"github.com/mwo-dk/coxswain/plugins/sdk-go/gen/coxswain/preview/types"
	"go.bytecodealliance.org/cm"
)

// Clip cuts s to at most max bytes, at a character's edge.
func Clip(s string, max int) string {
	if len(s) <= max {
		return s
	}
	end := max
	for end > 0 && !utf8.RuneStart(s[end]) {
		end--
	}
	return s[:end]
}

func most[T any](v []T, max int) []T {
	if len(v) > max {
		return v[:max]
	}
	return v
}

func names(v []string) cm.List[string] {
	out := make([]string, 0, min(len(v), MaxList))
	for _, s := range most(v, MaxList) {
		out = append(out, Clip(s, MaxName))
	}
	return cm.ToList(out)
}

// NewSpan is a run of text in a role, cut to its limit.
func NewSpan(text string, role Role) Span {
	return Span{Text: Clip(text, MaxSpan), Role: role, Link: cm.None[string]()}
}

// LinkSpan is a link: text that goes to target (a web address opens in the user's browser once
// they agree; anything else comes back as an Event's Follow).
func LinkSpan(text, target string) Span {
	return Span{Text: Clip(text, MaxSpan), Role: RoleLink, Link: cm.Some(Clip(target, MaxLink))}
}

// Plain is a line of plain text.
func Plain(text string) Line { return Line(cm.ToList([]Span{NewSpan(text, RolePlain)})) }

// Note is a short text, its lines as written, in all at most 64 KiB and 256 lines.
func Note(text string) Block {
	// The one rule of every SDK: split at "\n", one trailing empty line dropped, one trailing
	// "\r" per line cut; no text, no lines.
	out := []Line{}
	if s := Clip(text, MaxSpan); s != "" {
		for _, l := range most(strings.Split(strings.TrimSuffix(s, "\n"), "\n"), MaxList) {
			out = append(out, Plain(strings.TrimSuffix(l, "\r")))
		}
	}
	return types.BlockNote(cm.ToList(out))
}

// Fields is name and value pairs, each cut to its limit, at most 256.
func Fields(pairs ...[2]string) Block {
	out := make([]Field, 0, min(len(pairs), MaxList))
	for _, p := range most(pairs, MaxList) {
		out = append(out, Field{Name: Clip(p[0], MaxName), Value: Clip(p[1], MaxSpan)})
	}
	return types.BlockFields(cm.ToList(out))
}

// Text is a text block of lines lines, fetched as a [Want] of Lines; language ("go", "json") asks
// Coxswain to highlight it, empty for the plugin's own roles.
func Text(lines Count, language string) Block {
	return types.BlockText(types.TextBlock{Lines: lines, Language: Clip(language, MaxName)})
}

// Table is a table of columns and rows rows, fetched as a [Want] of Rows; no sort, no query.
func Table(columns []string, rows Count) Block {
	return types.BlockTable(types.TableBlock{Columns: names(columns), Rows: rows})
}

// Tree is a tree of roots roots with columns after the label, fetched as a [Want] of Children.
func Tree(columns []string, roots Count) Block {
	return types.BlockTree(types.TreeBlock{Columns: names(most(columns, MaxTreeColumns)), Roots: roots})
}

// NewButton is a button: its id (sent back in an Event's Press, as given) and label. An id
// Coxswain would refuse, empty or starting with "app:" (the app's own buttons), panics, as the
// other SDKs raise: it is the plugin's own mistake.
func NewButton(id, label string) Button {
	if id == "" || strings.HasPrefix(id, "app:") {
		panic(`coxswain: a button id may be neither empty nor start with "app:": ` + id)
	}
	return Button{ID: Clip(id, MaxName), Label: Clip(label, MaxName), Enabled: true}
}

// WithKey is b with a key it suggests ("n", "ctrl+right"), cut to its limit.
func WithKey(b Button, key string) Button { b.Key = Clip(key, MaxName); return b }

// WithPrompt is b asking for a line of text first, starting with value, cut to their limits.
func WithPrompt(b Button, prompt, value string) Button {
	b.Prompt, b.Value = Clip(prompt, MaxName), Clip(value, MaxName)
	return b
}

// WithTip is b with what it does in a sentence (the desktop app's tooltip), cut to its limit.
func WithTip(b Button, tip string) Button { b.Tip = Clip(tip, MaxName); return b }

// Buttons is a row of buttons, at most 256.
func Buttons(b ...Button) Block {
	return types.BlockButtons(types.ButtonsBlock{Buttons: cm.ToList(most(b, MaxList))})
}

// RowOf is a table row: one line a cell, exactly columns of them (cut, or filled with empty
// cells), each cut to 64 KiB.
func RowOf(cells []string, columns int) []Line {
	out := make([]Line, columns)
	for i := range out {
		c := ""
		if i < len(cells) {
			c = cells[i]
		}
		out[i] = Plain(c)
	}
	return out
}

// Split is a split of the blocks added under it, side by side (across) or one above another.
func Split(across bool) Block { return types.BlockSplit(types.SplitBlock{Across: across}) }

// Tabs is tabs of the blocks added under it.
func Tabs() Block { return types.BlockTabs(types.TabsBlock{}) }

// ViewBuilder builds a view block by block: [ViewBuilder.Block] adds one and gives its index;
// [ViewBuilder.Child] adds one under a container (a split or tabs) at a later index, as the
// contract wants. Block 0 is the root: with more than one block, make it a container.
type ViewBuilder struct {
	view   View
	blocks []Placed
	depth  map[uint32]int
}

// NewViewBuilder starts a view with a title, cut to 256 bytes.
func NewViewBuilder(title string) *ViewBuilder {
	return &ViewBuilder{view: View{Title: Clip(title, MaxTitle)}}
}

// Block adds a block with its id (unique in the session) and revision; its index.
func (b *ViewBuilder) Block(id, revision uint32, block Block) uint32 {
	b.blocks = append(b.blocks, Placed{ID: id, Revision: revision, Block: block})
	return uint32(len(b.blocks) - 1)
}

// Child adds a block under the container at parent (a split, which then shares its space evenly;
// or tabs, with the tab's label) and gives its index. When parent is no container, or is full (a
// split of 8, tabs of 256), it adds nothing and says false: an unattached block would break the
// view.
func (b *ViewBuilder) Child(parent uint32, label string, id, revision uint32, block Block) (uint32, bool) {
	if int(parent) >= len(b.blocks) {
		return 0, false
	}
	depth := b.depth[parent] + 1
	if depth > MaxDepth {
		return 0, false
	}
	p := &b.blocks[parent].Block
	at := uint32(len(b.blocks))
	if s := p.Split(); s != nil && s.Children.Len() < MaxSplit {
		children := append(append([]uint32{}, s.Children.Slice()...), at)
		n := len(children)
		shares := make([]uint8, n)
		for i := range shares {
			shares[i] = uint8(100 / n)
			if i < 100%n {
				shares[i]++
			}
		}
		s.Children, s.Shares = cm.ToList(children), cm.ToList(shares)
	} else if t := p.Tabs(); t != nil && t.Children.Len() < MaxList {
		t.Children = cm.ToList(append(append([]uint32{}, t.Children.Slice()...), at))
		t.Labels = cm.ToList(append(append([]string{}, t.Labels.Slice()...), Clip(label, MaxName)))
	} else {
		return 0, false
	}
	at = b.Block(id, revision, block)
	if b.depth == nil {
		b.depth = map[uint32]int{}
	}
	b.depth[at] = depth
	return at, true
}

// Status is a line for the status bar.
func (b *ViewBuilder) Status(s string) *ViewBuilder {
	b.view.Status = Clip(s, MaxName)
	return b
}

// Busy says work is still going on that changes the view by itself: Coxswain sends Tick events.
func (b *ViewBuilder) Busy(busy bool) *ViewBuilder {
	b.view.Busy = busy
	return b
}

// State is what the opener is handed back when Coxswain reopens the session (at most 64 KiB,
// else none).
func (b *ViewBuilder) State(state []byte) *ViewBuilder {
	if len(state) <= MaxState {
		b.view.State = cm.ToList(state)
	} else {
		b.view.State = cm.List[uint8]{}
	}
	return b
}

// Ask puts a question to answer before anything else.
func (b *ViewBuilder) Ask(question string, options []string) *ViewBuilder {
	b.view.Ask = cm.Some(types.Ask{Question: Clip(question, MaxName), Options: names(options)})
	return b
}

// Finish is the view, with at most 256 blocks.
func (b *ViewBuilder) Finish() View {
	v := b.view
	v.Blocks = cm.ToList(most(b.blocks, MaxList))
	return v
}
