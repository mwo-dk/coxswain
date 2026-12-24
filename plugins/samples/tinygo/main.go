// A Coxswain plugin in Go, built with TinyGo for wasip2: TinyGo's runtime imports WASI, which
// Coxswain's host gives sealed. It previews "tsv" files (a first line of column names, then rows,
// cells split by tabs) as a table whose rows Coxswain fetches as the user scrolls, and its Web
// view button switches to a web view of the file (web/, in the desktop app), whose Table button
// switches back. Its other
// reads exist for the host's tests: "probe" tries every way out WASI names and says what each
// got, "print" writes far more than the host keeps to stdout and stderr, "sleep" sleeps for an
// hour; "handles", "random", "exit" and "spin" go past the sealed WASI's limits (handles kept,
// random bytes asked for, exit, calls made). It also reads on threads (coxswain.Parallel): Find
// and Ask get a large file as chunks of whole lines.
package main

import (
	"bytes"
	"crypto/rand"
	"fmt"
	"io"
	"os"
	"strings"
	"time"

	"github.com/mwo-dk/coxswain/plugins/samples/tinygo/internal/wasi/cli/stdout"
	"github.com/mwo-dk/coxswain/plugins/samples/tinygo/internal/wasi/filesystem/preopens"
	"github.com/mwo-dk/coxswain/plugins/samples/tinygo/internal/wasi/random/random"
	instancenetwork "github.com/mwo-dk/coxswain/plugins/samples/tinygo/internal/wasi/sockets/instance-network"
	ipnamelookup "github.com/mwo-dk/coxswain/plugins/samples/tinygo/internal/wasi/sockets/ip-name-lookup"
	"github.com/mwo-dk/coxswain/plugins/samples/tinygo/internal/wasi/sockets/network"
	tcpcreatesocket "github.com/mwo-dk/coxswain/plugins/samples/tinygo/internal/wasi/sockets/tcp-create-socket"
	udpcreatesocket "github.com/mwo-dk/coxswain/plugins/samples/tinygo/internal/wasi/sockets/udp-create-socket"

	"github.com/mwo-dk/coxswain/plugins/sdk-go/coxswain"
	"github.com/mwo-dk/coxswain/plugins/sdk-go/gen/coxswain/preview/types"
	"go.bytecodealliance.org/cm"
)

const maxRows = 1000

// input reads file 0, the file asked about, through the host: the only way in.
func input() ([]byte, error) {
	return io.ReadAll(coxswain.Input())
}

// session is one open preview: the table's columns and rows, or a note of text.
type session struct {
	coxswain.Base
	columns []string
	rows    [][]string
	note    string
	web     bool
	// switchTo is the kind of view the last event asked for, given once to Switch; asked the kind
	// Switch gave, until Coxswain takes it (by asking for its view) or the next event (it was
	// refused).
	switchTo, asked *coxswain.Kind
	switched        int
	// answer, for the host's tests: what the next switch answers instead of the new kind's view.
	answer string
}

// webBlock is a web block of the page web/index.html, given file 0 whole when serve.
func webBlock(serve bool) coxswain.Block {
	var serves []cm.Tuple[types.File, coxswain.Range]
	if serve {
		serves = append(serves, cm.Tuple[types.File, coxswain.Range]{F0: 0, F1: coxswain.Range{Start: 0, End: ^uint64(0)}})
	}
	return types.BlockWeb(types.WebBlock{Entry: "index.html", Serves: cm.ToList(serves)})
}

func (s *session) View() coxswain.View {
	answer := ""
	if s.asked != nil {
		// Coxswain took the switch and asks for the new kind's view.
		s.web, s.asked, answer, s.answer = *s.asked == coxswain.KindWeb, nil, s.answer, ""
		s.switched++
		if answer == "no view" {
			panic("no view") // no answer: Coxswain ends the session
		}
	}
	if s.web {
		b := coxswain.NewViewBuilder("TSV")
		b.Block(4, 0, webBlock(true))
		return b.Finish()
	}
	var block coxswain.Block
	if s.columns != nil {
		block = coxswain.Table(s.columns, coxswain.CountExact(uint64(len(s.rows))))
	} else {
		block = coxswain.Note(s.note)
	}
	b := coxswain.NewViewBuilder("TSV")
	if s.columns == nil {
		b.Block(1, 0, block)
		return b.Finish()
	}
	root := b.Block(1, 0, coxswain.Split(false))
	b.Child(root, "", 2, 0, block)
	b.Child(root, "", 3, 0, coxswain.Buttons(coxswain.NewButton("web", "Web view")))
	if answer == "web in blocks" {
		b.Child(root, "", 4, 0, webBlock(false)) // refused: web is a kind of view of its own
	}
	if s.switched > 0 {
		b.Status(fmt.Sprintf("switched %d times", s.switched))
	}
	return b.Finish()
}

// Event: the Web view button switches to the web view, where the app offers it (the terminal app
// refuses the switch, and the table stays); the page's message "blocks" switches back.
func (s *session) Event(e coxswain.Event) (coxswain.Reply, error) {
	s.asked = nil
	var press, message string
	if p := e.Press(); p != nil {
		press = p.F0
	}
	if m := e.Message(); m != nil {
		message = *m
	}
	to := func(k coxswain.Kind, answer string) (coxswain.Reply, error) {
		s.switchTo, s.answer = &k, answer
		return coxswain.ReplyView(), nil
	}
	switch {
	case press == "web":
		return to(coxswain.KindWeb, "")
	case message == "blocks":
		return to(coxswain.KindBlocks, "")
	// For the host's tests: a switch answered with no view, or with blocks holding a web block.
	case press == "no-view":
		return to(coxswain.KindWeb, "no view")
	case message == "blocks-with-web":
		return to(coxswain.KindBlocks, "web in blocks")
	}
	return coxswain.ReplySame(), nil
}

func (s *session) Switch() (coxswain.Kind, bool) {
	s.asked, s.switchTo = s.switchTo, nil
	if s.asked == nil {
		return coxswain.KindBlocks, false
	}
	return *s.asked, true
}

func tsv(data []byte) *session {
	lines := strings.Split(strings.TrimRight(string(data), "\n"), "\n")
	s := &session{columns: strings.Split(lines[0], "\t")}
	for _, l := range lines[1:] {
		s.rows = append(s.rows, strings.Split(l, "\t"))
	}
	return s
}

func result(err error) string {
	if err != nil {
		return "refused: " + err.Error()
	}
	return "GOT IT"
}

// probe tries each way out and says what it got, one line each.
func probe() string {
	var out []string
	say := func(what, got string) { out = append(out, what+": "+got) }

	say("preopens", fmt.Sprint(len(preopens.GetDirectories().Slice())))
	_, err := os.ReadFile("/etc/passwd")
	say("read /etc/passwd", result(err))
	_, err = os.ReadDir("/")
	say("list /", result(err))
	_, err = os.ReadDir(".")
	say("list .", result(err))
	err = os.WriteFile("/tmp/coxswain-plugin-probe", []byte("x"), 0o600)
	say("write /tmp", result(err))
	say("environment", fmt.Sprint(len(os.Environ())))
	say("arguments", fmt.Sprint(len(os.Args)))
	n, err := os.Stdin.Read(make([]byte, 16))
	say("stdin", fmt.Sprintf("%d bytes, %v", n, err))

	net := instancenetwork.InstanceNetwork()
	tcp := tcpcreatesocket.CreateTCPSocket(network.IPAddressFamilyIPv4)
	if tcp.IsErr() {
		say("tcp socket", "refused: "+tcp.Err().String())
	} else {
		say("tcp socket", "GOT IT")
	}
	udp := udpcreatesocket.CreateUDPSocket(network.IPAddressFamilyIPv4)
	if udp.IsErr() {
		say("udp socket", "refused: "+udp.Err().String())
	} else {
		say("udp socket", "GOT IT")
	}
	lookup := ipnamelookup.ResolveAddresses(net, "localhost")
	if lookup.IsErr() {
		say("name lookup", "refused: "+lookup.Err().String())
	} else {
		say("name lookup", "GOT IT")
	}

	t0 := time.Now()
	time.Sleep(time.Millisecond)
	say("wall clock", t0.UTC().Format(time.RFC3339))
	b := make([]byte, 16)
	_, err = rand.Read(b)
	say("random", fmt.Sprintf("%v %x", err, b[:4]))
	return strings.Join(out, "\n")
}

// read makes the session for a read's id, or says why there is none.
func read(kind string) (*session, string) {
	note := func(t string) (*session, string) { return &session{note: t}, "" }
	switch kind {
	case "probe":
		return note(probe())
	case "print":
		line := strings.Repeat("x", 1023) + "\n"
		for i := 0; i < 4096; i++ { // 4 MiB each
			os.Stdout.WriteString(line)
			os.Stderr.WriteString(line)
		}
		return note("printed")
	case "handles":
		var kept []stdout.OutputStream
		for i := 0; i < 20000; i++ {
			kept = append(kept, stdout.GetStdout())
		}
		return note(fmt.Sprint(len(kept)))
	case "random":
		return note(fmt.Sprint(random.GetRandomBytes(2 << 20).Len()))
	case "exit":
		os.Exit(3)
	case "spin":
		out := stdout.GetStdout()
		for {
			out.Flush()
		}
	case "sleep":
		start := time.Now()
		time.Sleep(time.Hour)
		return note("slept " + time.Since(start).String())
	}
	data, err := input()
	if err != nil {
		return nil, err.Error()
	}
	if len(data) == 0 {
		return nil, "an empty file"
	}
	return tsv(data), ""
}

func (s *session) Fetch(block, revision uint32, want coxswain.Want) (coxswain.Chunk, error) {
	r := want.Rows()
	if r == nil || s.columns == nil {
		return coxswain.Chunk{}, fmt.Errorf("nothing to fetch")
	}
	var rows [][]coxswain.Line
	for i := r.Start; i < r.End && i < uint64(len(s.rows)) && len(rows) < maxRows; i++ {
		rows = append(rows, coxswain.RowOf(s.rows[i], len(s.columns)))
	}
	return coxswain.MakeChunk(coxswain.GotRows(rows)), nil
}

func (s *session) Text(cursor uint64) (string, *uint64, error) {
	t := s.note
	for _, r := range s.rows {
		t += strings.Join(r, "\t") + "\n"
	}
	return t, nil, nil
}

// lines is the sample's text on threads: file 0 cut after line ends, each chunk its lines, as
// they are (a TSV row is already a line of tab-separated cells).
type lines struct{}

func (lines) Split(kind string, parts uint32) ([]coxswain.Part, error) {
	f := coxswain.Input()
	size := f.Size()
	cuts := []uint64{0}
	buf := make([]byte, 4096)
	for i := uint64(1); i < uint64(parts); i++ {
		at := max(size*i/uint64(parts), cuts[len(cuts)-1])
		// On to the end of the line the cut falls in.
		for at < size {
			n, _ := f.ReadAt(buf, int64(at))
			if n == 0 {
				break
			}
			if end := bytes.IndexByte(buf[:n], '\n'); end >= 0 {
				at += uint64(end) + 1
				break
			}
			at += uint64(n)
		}
		if cuts[len(cuts)-1] < at && at < size {
			cuts = append(cuts, at)
		}
	}
	cuts = append(cuts, size)
	var out []coxswain.Part
	for i := 1; i < len(cuts); i++ {
		if cuts[i] > cuts[i-1] {
			out = append(out, coxswain.Part{Offset: cuts[i-1], Length: cuts[i] - cuts[i-1]})
		}
	}
	return out, nil
}

func (lines) Work(kind string, offset, length, cursor uint64) (string, *uint64, error) {
	// The chunk from cursor on, up to 256 KiB a call, cut after its last line end.
	want := min(length-cursor, 256*1024)
	buf := make([]byte, want)
	n, _ := coxswain.Input().ReadAt(buf, int64(offset+cursor))
	data := buf[:n]
	if cursor+want < length {
		if last := bytes.LastIndexByte(data, '\n'); last >= 0 {
			data = data[:last+1]
		}
	}
	end := cursor + uint64(len(data))
	if end >= length || len(data) == 0 {
		return strings.ToValidUTF8(string(data), "\uFFFD"), nil, nil
	}
	return strings.ToValidUTF8(string(data), "\uFFFD"), &end, nil
}

func init() {
	coxswain.ExportParallel(lines{})
	coxswain.Export(func(kind string, offer coxswain.Offer, state []byte) (coxswain.Plugin, error) {
		s, why := read(kind)
		if s == nil {
			return nil, fmt.Errorf("%s", why)
		}
		return s, nil
	})
}

func main() {}
