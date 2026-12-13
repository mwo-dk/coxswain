// A Coxswain plugin in Go, built with TinyGo for wasip2: TinyGo's runtime imports WASI, which
// Coxswain's host gives sealed. It previews "tsv" files (a first line of column names, then rows,
// cells split by tabs) as a table whose rows Coxswain fetches as the user scrolls. Its other
// reads exist for the host's tests: "probe" tries every way out WASI names and says what each
// got, "print" writes far more than the host keeps to stdout and stderr, "sleep" sleeps for an
// hour; "handles", "random", "exit" and "spin" go past the sealed WASI's limits (handles kept,
// random bytes asked for, exit, calls made).
package main

import (
	"crypto/rand"
	"fmt"
	"os"
	"strings"
	"time"

	"github.com/mwo-dk/coxswain/plugins/samples/tinygo/internal/coxswain/preview/host"
	"github.com/mwo-dk/coxswain/plugins/samples/tinygo/internal/coxswain/preview/preview"
	"github.com/mwo-dk/coxswain/plugins/samples/tinygo/internal/coxswain/preview/types"
	"github.com/mwo-dk/coxswain/plugins/samples/tinygo/internal/wasi/cli/stdout"
	"github.com/mwo-dk/coxswain/plugins/samples/tinygo/internal/wasi/filesystem/preopens"
	"github.com/mwo-dk/coxswain/plugins/samples/tinygo/internal/wasi/random/random"
	instancenetwork "github.com/mwo-dk/coxswain/plugins/samples/tinygo/internal/wasi/sockets/instance-network"
	ipnamelookup "github.com/mwo-dk/coxswain/plugins/samples/tinygo/internal/wasi/sockets/ip-name-lookup"
	"github.com/mwo-dk/coxswain/plugins/samples/tinygo/internal/wasi/sockets/network"
	tcpcreatesocket "github.com/mwo-dk/coxswain/plugins/samples/tinygo/internal/wasi/sockets/tcp-create-socket"
	udpcreatesocket "github.com/mwo-dk/coxswain/plugins/samples/tinygo/internal/wasi/sockets/udp-create-socket"

	"go.bytecodealliance.org/cm"
)

const maxRows = 1000

// input reads file 0, the file asked about, through the host: the only way in.
func input() ([]byte, error) {
	size := host.Size(0)
	if size.None() {
		return nil, fmt.Errorf("no file")
	}
	var out []byte
	for off := uint64(0); off < *size.Some(); {
		got := host.Read(0, off, 1<<20)
		if got.None() || got.Some().Len() == 0 {
			break
		}
		out = append(out, got.Some().Slice()...)
		off += uint64(got.Some().Len())
	}
	return out, nil
}

func strs(s []string) cm.List[string] { return cm.ToList(s) }

func plain(s string) types.Line {
	return types.Line(cm.ToList([]types.Span{{Text: s, Role: types.RolePlain}}))
}

// session is one open preview: the table's columns and rows, or a note of text.
type session struct {
	columns []string
	rows    [][]string
	note    string
}

var sessions = map[cm.Rep]*session{}
var next cm.Rep = 1

func (s *session) view() types.View {
	var block types.Block
	if s.columns != nil {
		block = types.BlockTable(types.TableBlock{Columns: strs(s.columns), Rows: types.CountExact(uint64(len(s.rows)))})
	} else {
		var lines []types.Line
		for _, l := range strings.Split(s.note, "\n") {
			lines = append(lines, plain(l))
		}
		block = types.BlockNote(cm.ToList(lines))
	}
	return types.View{Title: "TSV", Blocks: cm.ToList([]types.Placed{{ID: 1, Revision: 0, Block: block}})}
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

func init() {
	type opened = cm.Result[preview.TupleSessionKindViewShape, cm.Tuple3[preview.Session, preview.Kind, preview.View], preview.Error]
	type answered = cm.Result[preview.NextShape, preview.Next, preview.Error]
	type fetched = cm.Result[preview.ChunkShape, preview.Chunk, preview.Error]
	type texted = cm.Result[preview.TupleStringOptionU64Shape, cm.Tuple[string, cm.Option[uint64]], preview.Error]
	keep := func(s *session) preview.Session {
		rep := next
		next++
		sessions[rep] = s
		return preview.SessionResourceNew(rep)
	}
	preview.Exports.Session.Open = func(kind string, offer preview.Offer, state cm.Option[cm.List[uint8]]) opened {
		s, why := read(kind)
		if s == nil {
			return cm.Err[opened](preview.Error(why))
		}
		return cm.OK[opened](cm.Tuple3[preview.Session, preview.Kind, preview.View]{F0: keep(s), F1: types.KindBlocks, F2: s.view()})
	}
	preview.Exports.Session.OpenText = func(kind string) cm.Result[string, preview.Session, preview.Error] {
		s, why := read(kind)
		if s == nil {
			return cm.Err[cm.Result[string, preview.Session, preview.Error]](preview.Error(why))
		}
		return cm.OK[cm.Result[string, preview.Session, preview.Error]](keep(s))
	}
	preview.Exports.Session.Destructor = func(self cm.Rep) { delete(sessions, self) }
	preview.Exports.Session.Event = func(self cm.Rep, event preview.Event) answered {
		return cm.OK[answered](types.NextSame())
	}
	preview.Exports.Session.Fetch = func(self cm.Rep, block uint32, revision uint32, want preview.Want) fetched {
		s := sessions[self]
		r := want.Rows()
		if s == nil || r == nil || s.columns == nil {
			return cm.Err[fetched]("nothing to fetch")
		}
		var rows []cm.List[types.Line]
		for i := r.Start; i < r.End && i < uint64(len(s.rows)) && len(rows) < maxRows; i++ {
			cells := make([]types.Line, len(s.columns))
			for c := range cells {
				v := ""
				if c < len(s.rows[i]) {
					v = s.rows[i][c]
				}
				cells[c] = plain(v)
			}
			rows = append(rows, cm.ToList(cells))
		}
		return cm.OK[fetched](types.Chunk{Got: types.GotRows(cm.ToList(rows))})
	}
	preview.Exports.Session.Text = func(self cm.Rep, cursor uint64) texted {
		s := sessions[self]
		t := s.note
		for _, r := range s.rows {
			t += strings.Join(r, "\t") + "\n"
		}
		return cm.OK[texted](cm.Tuple[string, cm.Option[uint64]]{F0: t, F1: cm.None[uint64]()})
	}
	preview.Exports.Session.Proposed = func(self cm.Rep, offset uint64, length uint32) cm.Result[cm.List[uint8], cm.List[uint8], preview.Error] {
		return cm.Err[cm.Result[cm.List[uint8], cm.List[uint8], preview.Error]]("nothing proposed")
	}
	preview.Exports.Session.Decided = func(self cm.Rep, saved bool) answered {
		return cm.OK[answered](types.NextSame())
	}
}

func main() {}
