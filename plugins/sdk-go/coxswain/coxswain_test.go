package coxswain

import (
	"bufio"
	"io"
	"strings"
	"testing"
	"unicode/utf8"
)

func TestClipStaysOnACharacterEdge(t *testing.T) {
	s := strings.Repeat("é", 10) // two bytes each
	for max := 0; max < 25; max++ {
		got := Clip(s, max)
		if len(got) > max || !utf8.ValidString(got) {
			t.Fatalf("Clip(%d) = %q", max, got)
		}
	}
	if Clip("abc", 3) != "abc" {
		t.Fatal("a string within the limit is kept")
	}
}

func TestButtonIdsCoxswainWouldRefusePanic(t *testing.T) {
	for _, id := range []string{"", "app:settings", "app:"} {
		func() {
			defer func() {
				if recover() == nil {
					t.Errorf("NewButton(%q) did not panic", id)
				}
			}()
			NewButton(id, "x")
		}()
	}
	b := WithPrompt(WithTip(NewButton("next", "Next"), strings.Repeat("t", 5000)), "Go to", "1")
	if b.ID != "next" || len(b.Tip) != MaxName || b.Value != "1" {
		t.Errorf("%+v", b)
	}
}

func TestListsAndTextsAreCutToTheLimits(t *testing.T) {
	cols := make([]string, MaxList+5)
	for i := range cols {
		cols[i] = strings.Repeat("c", MaxName+1)
	}
	blk := Table(cols, CountExact(1))
	tb := blk.Table()
	if tb.Columns.Len() != MaxList || len(tb.Columns.Slice()[0]) != MaxName {
		t.Errorf("table columns %d x %d", tb.Columns.Len(), len(tb.Columns.Slice()[0]))
	}
	nb := Note(strings.Repeat("x\n", MaxList*2))
	note := *nb.Note()
	if note.Len() != MaxList {
		t.Errorf("note lines %d", note.Len())
	}
	if n := len(NewSpan(strings.Repeat("a", MaxSpan*2), RolePlain).Text); n != MaxSpan {
		t.Errorf("span %d", n)
	}
	var many []Button
	for i := 0; i < MaxList*2; i++ {
		many = append(many, NewButton("b", "b"))
	}
	bb := Buttons(many...)
	if bb.Buttons().Buttons.Len() != MaxList {
		t.Error("buttons not cut")
	}
	if len(RowOf([]string{"a", "b", "c"}, 2)) != 2 || len(RowOf([]string{"a"}, 3)) != 3 {
		t.Error("RowOf is exactly the columns")
	}
}

func TestViewBuilderSharesASplitAndLabelsTabs(t *testing.T) {
	b := NewViewBuilder("T")
	root := b.Block(1, 0, Split(true))
	for i := uint32(0); i < MaxSplit+2; i++ {
		_, ok := b.Child(root, "", 10+i, 0, Note("x"))
		if ok != (i < MaxSplit) {
			t.Fatalf("child %d attached: %v", i, ok)
		}
	}
	if _, ok := b.Child(99, "", 1, 0, Note("x")); ok {
		t.Fatal("no parent, no child")
	}
	if len(b.blocks) != 1+MaxSplit {
		t.Fatalf("a refused child left a block: %d", len(b.blocks))
	}
	v := b.Finish()
	blocks := v.Blocks.Slice()
	s := blocks[0].Block.Split()
	if s.Children.Len() != MaxSplit {
		t.Fatalf("children %d", s.Children.Len())
	}
	sum := 0
	for _, x := range s.Shares.Slice() {
		sum += int(x)
	}
	if sum != 100 || s.Shares.Len() != MaxSplit {
		t.Errorf("shares %v", s.Shares.Slice())
	}

	b = NewViewBuilder(strings.Repeat("t", MaxTitle*2))
	tabs := b.Block(1, 0, Tabs())
	b.Child(tabs, "one", 2, 0, Note("a"))
	b.Child(tabs, "two", 3, 0, Note("b"))
	b.State(make([]byte, MaxState+1))
	v = b.Finish()
	blocks = v.Blocks.Slice()
	tt := blocks[0].Block.Tabs()
	if tt.Children.Len() != 2 || tt.Labels.Slice()[1] != "two" || len(v.Title) != MaxTitle || v.State.Len() != 0 {
		t.Errorf("tabs %v, title %d, state %d", tt, len(v.Title), v.State.Len())
	}
}

func TestReplies(t *testing.T) {
	asked := false
	view := func() View { asked = true; return View{Title: "v"} }
	if n := ReplySame().next(view); !n.Same() || asked {
		t.Error("same asks for no view")
	}
	if n := ReplyView().next(view); n.View() == nil || n.View().Title != "v" || !asked {
		t.Error("view")
	}
	if n := ReplyPickFile(strings.Repeat("p", MaxName+1)).next(view); len(*n.PickFile()) != MaxName {
		t.Error("pick-file is cut")
	}
	if n := ReplyMessage("m").next(view); *n.Reply() != "m" {
		t.Error("message")
	}
}

func TestFileReadsSeeksAndReadsAt(t *testing.T) {
	data := []byte(strings.Repeat("0123456789", 3))
	f := FileFromBytes(data)
	if f.Size() != 30 {
		t.Fatal(f.Size())
	}
	all, err := io.ReadAll(f)
	if err != nil || string(all) != string(data) {
		t.Fatalf("ReadAll: %q %v", all, err)
	}
	if end, _ := f.Seek(-5, io.SeekEnd); end != 25 {
		t.Fatal(end)
	}
	b := make([]byte, 10)
	if n, err := f.Read(b); n != 5 || err != nil || string(b[:n]) != "56789" {
		t.Errorf("read at the end: %d %v %q", n, err, b[:n])
	}
	if n, err := f.ReadAt(b, 28); n != 2 || err != io.EOF {
		t.Errorf("ReadAt past the end: %d %v", n, err)
	}
	if _, err := f.Seek(-1, io.SeekStart); err == nil {
		t.Error("a negative position is refused")
	}
	f.Seek(0, io.SeekStart)
	line, err := bufio.NewReader(f).ReadString('5')
	if err != nil || line != "012345" {
		t.Errorf("bufio: %q %v", line, err)
	}
}

func TestFileReadsAreAtMostMaxRead(t *testing.T) {
	var asked []uint32
	f := newFile(0, 3*MaxRead, func(off uint64, n uint32) ([]byte, bool) {
		asked = append(asked, n)
		return make([]byte, n), true
	})
	if n, err := f.ReadAt(make([]byte, 3*MaxRead), 0); n != 3*MaxRead || err != nil {
		t.Fatal(n, err)
	}
	for _, n := range asked {
		if n > MaxRead {
			t.Errorf("asked the host for %d", n)
		}
	}
}

func TestNoteLinesAreSplitAsInEverySDK(t *testing.T) {
	lines := func(s string) []string {
		out := []string{}
		nb := Note(s)
		for _, l := range nb.Note().Slice() {
			out = append(out, l.Slice()[0].Text)
		}
		return out
	}
	for in, want := range map[string][]string{"": {}, "a\r\nb\n": {"a", "b"}, "a\n\n": {"a", ""}, "\n": {""}, "a\rb": {"a\rb"}} {
		got := lines(in)
		if len(got) != len(want) || strings.Join(got, "|") != strings.Join(want, "|") {
			t.Errorf("note %q: %q, want %q", in, got, want)
		}
	}
}

func TestContainersNestAtMostMaxDepthDeep(t *testing.T) {
	b := NewViewBuilder("t")
	at := b.Block(1, 0, Split(true))
	for i := 0; i < MaxDepth; i++ {
		var ok bool
		if at, ok = b.Child(at, "", uint32(10+i), 0, Split(true)); !ok {
			t.Fatalf("level %d refused", i+1)
		}
	}
	if _, ok := b.Child(at, "", 99, 0, Note("x")); ok {
		t.Error("a child past MaxDepth was added")
	}
}
