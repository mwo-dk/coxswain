//! A crafted code file of items inside items, each with a long name, and then many short
//! statements, each an item of its own (#1838): cutting it into passages for search by meaning
//! must not hold a copy of the long nested name for every statement. Measured by the bytes
//! allocated at most at once, with this program's own allocator, each allocation counted as
//! glibc's allocator takes it: at least 32 bytes, with its header, rounded to 16.
//! One test only in this file: the counts are the whole program's, and a second test would run
//! beside it.

use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};

struct Counted;
static NOW: AtomicUsize = AtomicUsize::new(0);
static PEAK: AtomicUsize = AtomicUsize::new(0);

/// What the allocator takes for `n` bytes.
fn taken(n: usize) -> usize {
    (n + 8).next_multiple_of(16).max(32)
}

fn grown(n: usize) {
    let n = taken(n);
    PEAK.fetch_max(NOW.fetch_add(n, Relaxed) + n, Relaxed);
}

fn shrunk(n: usize) {
    NOW.fetch_sub(taken(n), Relaxed);
}

// SAFETY: every call goes to the system's allocator as it came; only the sizes are counted.
unsafe impl GlobalAlloc for Counted {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        grown(l.size());
        unsafe { System.alloc(l) }
    }
    unsafe fn alloc_zeroed(&self, l: Layout) -> *mut u8 {
        grown(l.size());
        unsafe { System.alloc_zeroed(l) }
    }
    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        shrunk(l.size());
        unsafe { System.dealloc(p, l) }
    }
    unsafe fn realloc(&self, p: *mut u8, l: Layout, n: usize) -> *mut u8 {
        grown(n);
        shrunk(l.size());
        unsafe { System.realloc(p, l, n) }
    }
}

#[global_allocator]
static COUNTED: Counted = Counted;

/// The most bytes held at once while `text` is cut into passages, beyond what was held before.
fn peak(text: &str) -> usize {
    let before = NOW.load(Relaxed);
    PEAK.store(before, Relaxed);
    std::hint::black_box(coxswain_core::meaning::every_passage(text, "crafted.rs"));
    PEAK.load(Relaxed) - before
}

/// `levels` items inside items, each named with 80 characters and holding a statement before
/// the next, then `statements` statements on the deepest level.
fn nested(levels: usize, statements: usize) -> String {
    let mut text: String = (0..levels).map(|i| format!("fn f{i:0>78}() {{\nx;\n")).collect();
    text.push_str(&"x;\n".repeat(statements));
    text
}

#[test]
fn a_file_of_long_nested_names_takes_no_more_memory_than_a_flat_one() {
    let statements = 20_000;
    let flat = nested(0, statements);
    let deep = nested(40, statements);
    // Each statement is still a piece of its own, named after the 40 items it is in.
    let p = coxswain_core::meaning::every_passage(&deep, "crafted.rs");
    assert!(p.iter().any(|(p, _)| p.heading.matches(" › ").count() == 39), "the statements are named after their items");
    drop(p);
    let (flat, deep) = (peak(&flat), peak(&deep));
    // The 40 names add a few kilobytes and a heading to each passage, not a copy per statement
    // (which held about 70 MB here).
    assert!(deep <= 2 * flat + (1 << 20), "a deep file held {deep} bytes at once, a flat one {flat}");
}
