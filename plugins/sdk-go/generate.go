// Package sdk holds only the generate directives: the contract's bindings and the limits.
// Run `go generate ./...` here after the contract (../../crates/coxswain-core/wit/preview.wit)
// changes, and commit what it makes; CI regenerates it and fails on a difference.
package sdk

//go:generate rm -rf gen
//go:generate cp ../../crates/coxswain-core/wit/preview.wit wit/deps/coxswain/preview.wit
//go:generate go tool wit-bindgen-go generate -o gen ./wit
//go:generate python3 genlimits.py
