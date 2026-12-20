// Package coxswain is the Go SDK for Coxswain plugins: a previewer for a file format Coxswain
// does not read itself, built with TinyGo as a sealed WebAssembly component.
//
// Coxswain opens a session on a file when its preview opens. The plugin answers with a view, a
// list of building blocks (notes, fields, text, tables, trees, pictures, pages, steps, grids,
// buttons, choices) Coxswain draws in both apps, and answers each user event with the next view.
// Large blocks are never sent whole: a view says how many lines or rows there are, and Coxswain
// fetches what is on screen. The plugin gets the files it is handed, read-only and by number
// ([File]), and nothing else.
//
// A plugin implements [Plugin] (embedding [Base] for the methods it does not need) and registers
// itself with [Export] in an init function; main stays empty:
//
//	func init() {
//		coxswain.Export(func(kind string, offer coxswain.Offer, state []byte) (coxswain.Plugin, error) {
//			return &csv{...}, nil
//		})
//	}
//
//	func main() {}
//
// The helpers ([Note], [Fields], [Table], [Buttons], [ViewBuilder] and the rest) cut what they
// make to the contract's limits (limits.go), so Coxswain never refuses a view for being too big,
// and never make what its checks refuse (a button id starting with "app:").
//
// Only [Export] and [Input], [OpenFile] need the host: they are built under TinyGo. Everything
// else compiles and tests with plain Go.
package coxswain
