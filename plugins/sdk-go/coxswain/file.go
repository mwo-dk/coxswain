package coxswain

import (
	"errors"
	"io"
)

// File is a file Coxswain handed in: read-only, by number. [Input] is the file asked about,
// [OpenFile] any number (a companion the manifest names, a file the user picked for the session).
// It is an [io.Reader], [io.Seeker] and [io.ReaderAt]. Reads go to the host at most 1 MiB at a
// time; wrap it in a [bufio.Reader] for many small reads.
type File struct {
	number uint32
	size   uint64
	at     uint64
	read   func(offset uint64, length uint32) ([]byte, bool)
}

var (
	_ io.Reader   = (*File)(nil)
	_ io.Seeker   = (*File)(nil)
	_ io.ReaderAt = (*File)(nil)
)

// FileFromBytes is a File over memory, for a plugin's own tests.
func FileFromBytes(b []byte) *File {
	return newFile(0, uint64(len(b)), func(offset uint64, length uint32) ([]byte, bool) {
		if offset >= uint64(len(b)) {
			return nil, true
		}
		return b[offset:min(offset+uint64(length), uint64(len(b)))], true
	})
}

func newFile(number uint32, size uint64, read func(uint64, uint32) ([]byte, bool)) *File {
	return &File{number: number, size: size, read: read}
}

// Number is the file's number, as a bytes, media or web block names it.
func (f *File) Number() uint32 { return f.number }

// Size is the file's size in bytes.
func (f *File) Size() uint64 { return f.size }

// Read reads from the position and moves it.
func (f *File) Read(p []byte) (int, error) {
	if f.at >= f.size {
		return 0, io.EOF
	}
	n, err := f.ReadAt(p, int64(f.at))
	f.at += uint64(n)
	if n > 0 && err == io.EOF {
		err = nil
	}
	return n, err
}

// ReadAt reads from off without moving the position, as [io.ReaderAt] says: fewer bytes than
// asked for come with an error.
func (f *File) ReadAt(p []byte, off int64) (int, error) {
	if off < 0 {
		return 0, errors.New("negative offset")
	}
	done := 0
	for done < len(p) {
		pos := uint64(off) + uint64(done)
		if pos >= f.size {
			return done, io.EOF
		}
		want := uint32(min(uint64(len(p)-done), f.size-pos, MaxRead))
		got, ok := f.read(pos, want)
		if !ok {
			return done, errors.New("the file is not there")
		}
		if len(got) == 0 {
			return done, io.ErrUnexpectedEOF
		}
		done += copy(p[done:], got)
	}
	return done, nil
}

// Seek moves the position; one past the end is allowed, as for any file.
func (f *File) Seek(offset int64, whence int) (int64, error) {
	var base int64
	switch whence {
	case io.SeekStart:
	case io.SeekCurrent:
		base = int64(f.at)
	case io.SeekEnd:
		base = int64(f.size)
	default:
		return 0, errors.New("bad whence")
	}
	if base+offset < 0 {
		return 0, errors.New("seek out of range")
	}
	f.at = uint64(base + offset)
	return int64(f.at), nil
}
