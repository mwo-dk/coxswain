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
}

func (s *session) View() coxswain.View {
	var block coxswain.Block
	if s.columns != nil {
		block = coxswain.Table(s.columns, coxswain.CountExact(uint64(len(s.rows))))
	} else {
		block = coxswain.Note(s.note)
	}
	b := coxswain.NewViewBuilder("TSV")
	b.Block(1, 0, block)
	return b.Finish()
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

func init() {
	coxswain.Export(func(kind string, offer coxswain.Offer, state []byte) (coxswain.Plugin, error) {
		s, why := read(kind)
		if s == nil {
			return nil, fmt.Errorf("%s", why)
		}
		return s, nil
	})
}

func main() {}
