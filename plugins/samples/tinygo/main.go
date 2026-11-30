// A Coxswain plugin in Go, built with TinyGo for wasip2: TinyGo's runtime imports WASI, which
// Coxswain's host gives sealed. It reads "tsv" files (a first line of column names, then rows,
// cells split by tabs) into a table. Its other kinds exist for the host's tests: "probe" tries
// every way out WASI names and says what each got, "print" writes far more than the host keeps
// to stdout and stderr, "sleep" sleeps for an hour; "handles", "random", "exit" and "spin" go
// past the sealed WASI's limits (handles kept, random bytes asked for, exit, calls made).
package main

import (
	"crypto/rand"
	"fmt"
	"os"
	"strings"
	"time"

	"github.com/mwo-dk/coxswain/plugins/samples/tinygo/internal/coxswain/plugin/host"
	"github.com/mwo-dk/coxswain/plugins/samples/tinygo/internal/coxswain/plugin/reader"
	"github.com/mwo-dk/coxswain/plugins/samples/tinygo/internal/coxswain/plugin/types"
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

func tsv(data []byte) types.Preview {
	lines := strings.Split(strings.TrimRight(string(data), "\n"), "\n")
	columns := strings.Split(lines[0], "\t")
	var rows []cm.List[string]
	for _, l := range lines[1:] {
		if len(rows) == maxRows {
			break
		}
		cells := strings.Split(l, "\t")
		row := make([]string, len(columns))
		copy(row, cells)
		rows = append(rows, strs(row))
	}
	return types.Preview{
		Title:   "TSV",
		Text:    string(data),
		Content: types.ContentTable(types.Table{Columns: strs(columns), Rows: cm.ToList(rows), Total: cm.Some(uint64(len(lines) - 1))}),
	}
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

func readFile(kind string) cm.Result[reader.PreviewShape, types.Preview, string] {
	type R = cm.Result[reader.PreviewShape, types.Preview, string]
	text := func(title, t string) R {
		return cm.OK[R](types.Preview{Title: title, Text: t, Content: types.ContentText(t)})
	}
	switch kind {
	case "probe":
		return text("probe", probe())
	case "print":
		line := strings.Repeat("x", 1023) + "\n"
		for i := 0; i < 4096; i++ { // 4 MiB each
			os.Stdout.WriteString(line)
			os.Stderr.WriteString(line)
		}
		return text("print", "printed")
	case "handles":
		var kept []stdout.OutputStream
		for i := 0; i < 20000; i++ {
			kept = append(kept, stdout.GetStdout())
		}
		return text("handles", fmt.Sprint(len(kept)))
	case "random":
		return text("random", fmt.Sprint(random.GetRandomBytes(2<<20).Len()))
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
		return text("sleep", "slept "+time.Since(start).String())
	}
	data, err := input()
	if err != nil {
		return cm.Err[R](err.Error())
	}
	if len(data) == 0 {
		return cm.Err[R]("an empty file")
	}
	return cm.OK[R](tsv(data))
}

func init() {
	reader.Exports.ReadFile = readFile
}

func main() {}
