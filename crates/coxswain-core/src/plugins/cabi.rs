//! The component model's canonical ABI by hand, for the wasmi engine (`interp`), which has no
//! component model of its own: what wasmtime does for the other engine (#1198).
//!
//! A value crosses as a [`Val`] of a [`Ty`], the type the component declares (checked against
//! the contract when it loads). Lifting reads the plugin's memory and checks everything it is
//! given: every pointer and length against the memory, every list's alignment, every string's
//! UTF-8, every case number and handle; and it counts what it copies out against a budget
//! (`limits::MAX_RESULT`), as wasmtime's hostcall fuel does, so an answer past it costs no more.
//! Lowering writes into memory the plugin hands out with its own `cabi_realloc` (`Guest`).

use wasmi::{F32, F64};
use wasmi::{Val as W, ValType};

/// A component value type, its aliases resolved; tuples, enums, options and results kept apart
/// for comparing against the contract, laid out as records and variants.
#[derive(Debug, Clone, PartialEq)]
pub(super) enum Ty {
    Bool,
    S8,
    U8,
    S16,
    U16,
    S32,
    U32,
    S64,
    U64,
    F32,
    F64,
    Char,
    String,
    List(Box<Ty>),
    Record(Vec<(String, Ty)>),
    Tuple(Vec<Ty>),
    Variant(Vec<(String, Option<Ty>)>),
    Enum(Vec<String>),
    Option(Box<Ty>),
    Result(Option<Box<Ty>>, Option<Box<Ty>>),
    /// At most 32 (`interp` refuses more).
    Flags(Vec<String>),
    /// A resource, by its number in the component (`interp::Res`).
    Own(u32),
    Borrow(u32),
}

/// Whether a type the plugin declared, `got`, is the one the host gives, `want`. A resource is
/// any resource of its kind (own or borrow): the host checks each handle's kind itself. An
/// enum need only begin with the cases named: the host gives no other.
pub(super) fn fits(want: &Ty, got: &Ty) -> bool {
    let all = |w: &[Ty], g: &[Ty]| w.len() == g.len() && w.iter().zip(g).all(|(w, g)| fits(w, g));
    let opt = |w: &Option<Box<Ty>>, g: &Option<Box<Ty>>| match (w, g) {
        (Some(w), Some(g)) => fits(w, g),
        (None, None) => true,
        _ => false,
    };
    match (want, got) {
        (Ty::Own(_), Ty::Own(_)) | (Ty::Borrow(_), Ty::Borrow(_)) => true,
        (Ty::List(w), Ty::List(g)) | (Ty::Option(w), Ty::Option(g)) => fits(w, g),
        (Ty::Tuple(w), Ty::Tuple(g)) => all(w, g),
        (Ty::Record(w), Ty::Record(g)) => w.len() == g.len() && w.iter().zip(g).all(|(w, g)| w.0 == g.0 && fits(&w.1, &g.1)),
        (Ty::Variant(w), Ty::Variant(g)) => {
            w.len() == g.len()
                && w.iter().zip(g).all(|(w, g)| {
                    w.0 == g.0
                        && match (&w.1, &g.1) {
                            (Some(w), Some(g)) => fits(w, g),
                            (None, None) => true,
                            _ => false,
                        }
                })
        }
        (Ty::Enum(w), Ty::Enum(g)) => g.starts_with(w),
        (Ty::Result(wo, we), Ty::Result(go, ge)) => opt(wo, go) && opt(we, ge),
        (w, g) => w == g,
    }
}

/// What each value the host makes while it lifts costs of the lift budget (`MAX_RESULT`), the
/// plugin's bytes aside: so a list or record of items of no size is bounded too, at most
/// `MAX_RESULT / VAL_COST` values (a few hundred MiB of `Val`), while an answer of a million
/// short strings, as wasmtime lifts it, still fits.
pub(super) const VAL_COST: u64 = 8;

/// A value: records and tuples as `Record`; variants, enums, options (0 none, 1 some) and results
/// (0 ok, 1 error) as `Variant`, by case number. A resource as its representation on the host's
/// side of it: the plugin's handle is never handed out.
#[derive(Debug, Clone, PartialEq)]
pub(super) enum Val {
    Bool(bool),
    S8(i8),
    U8(u8),
    S16(i16),
    U16(u16),
    S32(i32),
    U32(u32),
    S64(i64),
    U64(u64),
    F32(f32),
    F64(f64),
    Char(char),
    String(String),
    /// A `list<u8>`, kept as bytes.
    Bytes(Vec<u8>),
    List(Vec<Val>),
    Record(Vec<Val>),
    Variant(u32, Option<Box<Val>>),
    Flags(u32),
    Own(u32),
    Borrow(u32),
}

impl Val {
    pub(super) fn case(n: u32, v: Option<Val>) -> Val {
        Val::Variant(n, v.map(Box::new))
    }
    pub(super) fn none() -> Val {
        Val::Variant(0, None)
    }
    pub(super) fn some(v: Val) -> Val {
        Val::case(1, Some(v))
    }
    pub(super) fn ok(v: Option<Val>) -> Val {
        Val::case(0, v)
    }
    pub(super) fn err(v: Option<Val>) -> Val {
        Val::case(1, v)
    }
}

/// Why lifting or lowering stopped.
#[derive(Debug)]
pub(super) enum Fault {
    /// The plugin gave what the ABI does not allow; or, lowering, the host a value not of its type.
    Trap(String),
    /// More than the budget was copied out.
    Budget,
    /// The plugin's own code failed while it was asked for memory (`cabi_realloc`).
    Guest(wasmi::Error),
}

pub(super) type R<T> = Result<T, Fault>;

fn trap<T>(m: impl Into<String>) -> R<T> {
    Err(Fault::Trap(m.into()))
}

fn align_to(n: u32, a: u32) -> u32 {
    n.div_ceil(a) * a
}

fn disc_size(cases: usize) -> u32 {
    if cases <= 256 {
        1
    } else if cases <= 65_536 {
        2
    } else {
        4
    }
}

fn join(a: ValType, b: ValType) -> ValType {
    match (a, b) {
        _ if a == b => a,
        (ValType::I32, ValType::F32) | (ValType::F32, ValType::I32) => ValType::I32,
        _ => ValType::I64,
    }
}

impl Ty {
    /// The fields of a record or tuple.
    fn fields(&self) -> Option<Fields<'_>> {
        match self {
            Ty::Record(fs) => Some(Fields::Record(fs.iter())),
            Ty::Tuple(ts) => Some(Fields::Tuple(ts.iter())),
            _ => None,
        }
    }

    /// The cases of a variant, enum, option or result, each with its payload's type.
    fn cases(&self) -> Option<Cases<'_>> {
        match self {
            Ty::Variant(cs) => Some(Cases::Variant(cs)),
            Ty::Enum(names) => Some(Cases::Enum(names.len())),
            Ty::Option(t) => Some(Cases::Two(None, Some(t))),
            Ty::Result(o, e) => Some(Cases::Two(o.as_deref(), e.as_deref())),
            _ => None,
        }
    }

    pub(super) fn align(&self) -> u32 {
        match self {
            Ty::Bool | Ty::S8 | Ty::U8 => 1,
            Ty::S16 | Ty::U16 => 2,
            Ty::S32 | Ty::U32 | Ty::F32 | Ty::Char | Ty::Own(_) | Ty::Borrow(_) | Ty::String | Ty::List(_) => 4,
            Ty::S64 | Ty::U64 | Ty::F64 => 8,
            Ty::Flags(n) => flags_size(n.len()).max(1),
            Ty::Enum(n) => disc_size(n.len()),
            Ty::Option(t) => t.align(),
            t => {
                if let Some(fs) = t.fields() {
                    fs.map(|f| f.align()).max().unwrap_or(1)
                } else {
                    let cs = t.cases().unwrap_or(Cases::Enum(0));
                    disc_size(cs.len()).max(max_case_align(&cs))
                }
            }
        }
    }

    pub(super) fn size(&self) -> u32 {
        match self {
            Ty::Bool | Ty::S8 | Ty::U8 => 1,
            Ty::S16 | Ty::U16 => 2,
            Ty::S32 | Ty::U32 | Ty::F32 | Ty::Char | Ty::Own(_) | Ty::Borrow(_) => 4,
            Ty::S64 | Ty::U64 | Ty::F64 | Ty::String | Ty::List(_) => 8,
            Ty::Flags(n) => flags_size(n.len()),
            Ty::Enum(n) => disc_size(n.len()),
            Ty::Option(t) => {
                let a = t.align();
                align_to(a + t.size(), a)
            }
            t => {
                if let Some(fs) = t.fields() {
                    let mut s = 0;
                    for f in fs {
                        s = align_to(s, f.align()) + f.size();
                    }
                    align_to(s, t.align())
                } else {
                    let cs = t.cases().unwrap_or(Cases::Enum(0));
                    let s = align_to(disc_size(cs.len()), max_case_align(&cs));
                    let payload = cs.payloads().map(|c| c.size()).max().unwrap_or(0);
                    align_to(s + payload, t.align())
                }
            }
        }
    }

    /// Where a variant's payload starts.
    fn payload_at(cases: &Cases<'_>) -> u32 {
        align_to(disc_size(cases.len()), max_case_align(cases))
    }

    /// The core values this type is flattened to.
    pub(super) fn flat(&self, out: &mut Vec<ValType>) {
        match self {
            Ty::S64 | Ty::U64 => out.push(ValType::I64),
            Ty::F32 => out.push(ValType::F32),
            Ty::F64 => out.push(ValType::F64),
            Ty::String | Ty::List(_) => out.extend([ValType::I32, ValType::I32]),
            Ty::Bool | Ty::S8 | Ty::U8 | Ty::S16 | Ty::U16 | Ty::S32 | Ty::U32 | Ty::Char | Ty::Own(_) | Ty::Borrow(_) | Ty::Flags(_) | Ty::Enum(_) => out.push(ValType::I32),
            t => {
                if let Some(fs) = t.fields() {
                    for f in fs {
                        f.flat(out);
                    }
                } else {
                    out.push(ValType::I32);
                    out.extend(joined(&t.cases().unwrap_or(Cases::Enum(0))));
                }
            }
        }
    }

    pub(super) fn flat_len(&self) -> usize {
        let mut v = Vec::new();
        self.flat(&mut v);
        v.len()
    }
}

fn flags_size(n: usize) -> u32 {
    match n {
        0 => 0,
        1..=8 => 1,
        9..=16 => 2,
        _ => 4,
    }
}

/// A record's or tuple's field types, in order.
enum Fields<'a> {
    Record(std::slice::Iter<'a, (String, Ty)>),
    Tuple(std::slice::Iter<'a, Ty>),
}

impl<'a> Iterator for Fields<'a> {
    type Item = &'a Ty;
    fn next(&mut self) -> Option<&'a Ty> {
        match self {
            Fields::Record(i) => i.next().map(|f| &f.1),
            Fields::Tuple(i) => i.next(),
        }
    }
    fn size_hint(&self) -> (usize, Option<usize>) {
        match self {
            Fields::Record(i) => i.size_hint(),
            Fields::Tuple(i) => i.size_hint(),
        }
    }
}

impl ExactSizeIterator for Fields<'_> {}

/// A variant's cases, each with its payload's type: made without allocating, as a lift takes
/// them for every value.
#[derive(Clone, Copy)]
enum Cases<'a> {
    Variant(&'a [(String, Option<Ty>)]),
    /// An enum's cases, none with a payload.
    Enum(usize),
    /// An option's or a result's two.
    Two(Option<&'a Ty>, Option<&'a Ty>),
}

impl<'a> Cases<'a> {
    fn len(&self) -> usize {
        match self {
            Cases::Variant(cs) => cs.len(),
            Cases::Enum(n) => *n,
            Cases::Two(..) => 2,
        }
    }
    /// Case `n`'s payload type, if it is a case.
    fn get(&self, n: usize) -> Option<Option<&'a Ty>> {
        match self {
            Cases::Variant(cs) => cs.get(n).map(|c| c.1.as_ref()),
            Cases::Enum(k) => (n < *k).then_some(None),
            Cases::Two(a, b) => [*a, *b].get(n).copied(),
        }
    }
    fn payloads(&self) -> impl Iterator<Item = &'a Ty> + use<'a> {
        let c = *self;
        (0..c.len()).filter_map(move |i| c.get(i).flatten())
    }
}

fn max_case_align(cases: &Cases<'_>) -> u32 {
    cases.payloads().map(|c| c.align()).max().unwrap_or(1)
}

/// The payload slots of a variant: each case's flat values, joined slot by slot.
fn joined(cases: &Cases<'_>) -> Vec<ValType> {
    let mut out: Vec<ValType> = Vec::new();
    for c in cases.payloads() {
        let mut f = Vec::new();
        c.flat(&mut f);
        for (i, t) in f.into_iter().enumerate() {
            match out.get_mut(i) {
                Some(o) => *o = join(*o, t),
                None => out.push(t),
            }
        }
    }
    out
}

/// The plugin's resource handles, one table for every resource type.
#[derive(Default)]
pub(super) struct Handles {
    slots: Vec<Option<Slot>>,
    free: Vec<u32>,
}

#[derive(Clone, Copy)]
struct Slot {
    res: u32,
    rep: u32,
}

/// Handles the plugin may hold at once.
pub(super) const MAX_HANDLES: usize = 100_000;

impl Handles {
    /// A new handle of resource `res` for `rep`. Handle 0 is never one.
    pub(super) fn add(&mut self, res: u32, rep: u32) -> R<u32> {
        let s = Some(Slot { res, rep });
        if let Some(i) = self.free.pop() {
            self.slots[i as usize] = s;
            return Ok(i + 1);
        }
        if self.slots.len() >= MAX_HANDLES {
            return trap(format!("more than {MAX_HANDLES} handles at once"));
        }
        self.slots.push(s);
        Ok(self.slots.len() as u32)
    }

    fn slot(&self, h: u32) -> Option<Slot> {
        *self.slots.get((h as usize).checked_sub(1)?)?
    }

    /// The representation behind handle `h` of `res`.
    pub(super) fn rep(&self, h: u32, res: u32) -> R<u32> {
        match self.slot(h) {
            Some(s) if s.res == res => Ok(s.rep),
            _ => trap("no such handle"),
        }
    }

    /// Takes handle `h` of `res` out of the table: its representation.
    pub(super) fn take(&mut self, h: u32, res: u32) -> R<u32> {
        let rep = self.rep(h, res)?;
        self.slots[h as usize - 1] = None;
        self.free.push(h - 1);
        Ok(rep)
    }
}

/// Lifting out of the plugin's memory.
pub(super) struct Lift<'a> {
    pub mem: &'a [u8],
    pub handles: &'a mut Handles,
    /// Bytes that may still be copied out.
    pub budget: &'a mut u64,
}

impl Lift<'_> {
    fn spend(&mut self, n: u64) -> R<()> {
        *self.budget = self.budget.checked_sub(n).ok_or(Fault::Budget)?;
        Ok(())
    }

    fn bytes(&self, at: u32, n: u64) -> R<&[u8]> {
        let end = u64::from(at) + n;
        if end > self.mem.len() as u64 {
            return trap("a pointer out of the plugin's memory");
        }
        Ok(&self.mem[at as usize..end as usize])
    }

    fn uint(&self, at: u32, n: u32) -> R<u64> {
        let b = self.bytes(at, u64::from(n))?;
        let mut v = [0u8; 8];
        v[..n as usize].copy_from_slice(b);
        Ok(u64::from_le_bytes(v))
    }

    fn string(&mut self, ptr: u32, len: u32) -> R<Val> {
        self.spend(u64::from(len))?;
        let b = self.bytes(ptr, u64::from(len))?;
        match std::str::from_utf8(b) {
            Ok(s) => Ok(Val::String(s.to_owned())),
            Err(_) => trap("a string not in UTF-8"),
        }
    }

    fn list(&mut self, e: &Ty, ptr: u32, len: u32) -> R<Val> {
        let (size, align) = (e.size(), e.align());
        if !ptr.is_multiple_of(align) {
            return trap("a list not aligned");
        }
        let total = u64::from(len) * u64::from(size);
        self.bytes(ptr, total)?;
        if *e == Ty::U8 {
            self.spend(total)?;
            return Ok(Val::Bytes(self.bytes(ptr, total)?.to_vec()));
        }
        // Charged in what the host makes of it, one value each, not in the plugin's bytes: a
        // list of empty records is long in no memory at all.
        self.spend(u64::from(len) * VAL_COST)?;
        (0..len).map(|i| self.load_at(e, ptr + i * size)).collect::<R<Vec<_>>>().map(Val::List)
    }

    fn handle(&mut self, t: &Ty, h: u32) -> R<Val> {
        match t {
            Ty::Own(r) => Ok(Val::Own(self.handles.take(h, *r)?)),
            Ty::Borrow(r) => Ok(Val::Borrow(self.handles.rep(h, *r)?)),
            _ => trap("not a handle"),
        }
    }

    fn char(c: u32) -> R<Val> {
        char::from_u32(c).map(Val::Char).map_or_else(|| trap("not a character"), Ok)
    }

    /// The value of type `t` at `at`.
    /// The value of type `t` at `at`, which must be aligned for it.
    pub(super) fn load(&mut self, t: &Ty, at: u32) -> R<Val> {
        if !at.is_multiple_of(t.align()) {
            return trap("a value not aligned");
        }
        self.load_at(t, at)
    }

    /// `load` at a place aligned by its container: a list's own pointer, a field's offset.
    fn load_at(&mut self, t: &Ty, at: u32) -> R<Val> {
        Ok(match t {
            Ty::Bool => Val::Bool(self.uint(at, 1)? != 0),
            Ty::S8 => Val::S8(self.uint(at, 1)? as i8),
            Ty::U8 => Val::U8(self.uint(at, 1)? as u8),
            Ty::S16 => Val::S16(self.uint(at, 2)? as i16),
            Ty::U16 => Val::U16(self.uint(at, 2)? as u16),
            Ty::S32 => Val::S32(self.uint(at, 4)? as i32),
            Ty::U32 => Val::U32(self.uint(at, 4)? as u32),
            Ty::S64 => Val::S64(self.uint(at, 8)? as i64),
            Ty::U64 => Val::U64(self.uint(at, 8)?),
            Ty::F32 => Val::F32(f32::from_bits(self.uint(at, 4)? as u32)),
            Ty::F64 => Val::F64(f64::from_bits(self.uint(at, 8)?)),
            Ty::Char => Self::char(self.uint(at, 4)? as u32)?,
            Ty::String => {
                let (p, l) = (self.uint(at, 4)? as u32, self.uint(past(at, 4)?, 4)? as u32);
                self.string(p, l)?
            }
            Ty::List(e) => {
                let (p, l) = (self.uint(at, 4)? as u32, self.uint(past(at, 4)?, 4)? as u32);
                self.list(e, p, l)?
            }
            Ty::Flags(n) => Val::Flags(self.uint(at, flags_size(n.len()))? as u32 & mask(n.len())),
            Ty::Own(_) | Ty::Borrow(_) => {
                let h = self.uint(at, 4)? as u32;
                self.handle(t, h)?
            }
            t => {
                if let Some(fs) = t.fields() {
                    let mut off = 0;
                    self.spend(fs.len() as u64 * VAL_COST)?;
                    let mut out = Vec::with_capacity(fs.len());
                    for f in fs {
                        off = align_to(off, f.align());
                        out.push(self.load_at(f, past(at, off)?)?);
                        off += f.size();
                    }
                    Val::Record(out)
                } else {
                    let cs = t.cases().unwrap_or(Cases::Enum(0));
                    let n = self.uint(at, disc_size(cs.len()))? as u32;
                    let Some(c) = cs.get(n as usize) else {
                        return trap("a case that is not one");
                    };
                    let payload = match c {
                        Some(c) => {
                            self.spend(VAL_COST)?;
                            Some(Box::new(self.load_at(c, past(at, Ty::payload_at(&cs))?)?))
                        }
                        None => None,
                    };
                    Val::Variant(n, payload)
                }
            }
        })
    }

    /// The value of type `t` from flat core values, taken from the front of `vals`.
    pub(super) fn flat(&mut self, t: &Ty, vals: &mut std::slice::Iter<'_, W>) -> R<Val> {
        let mut next = || vals.next().cloned().ok_or_else(|| Fault::Trap("too few values".into()));
        let i32_of = |w: W| match w {
            W::I32(x) => Ok(x),
            _ => trap("a value not of its type"),
        };
        Ok(match t {
            Ty::Bool => Val::Bool(i32_of(next()?)? != 0),
            Ty::S8 => Val::S8(i32_of(next()?)? as i8),
            Ty::U8 => Val::U8(i32_of(next()?)? as u8),
            Ty::S16 => Val::S16(i32_of(next()?)? as i16),
            Ty::U16 => Val::U16(i32_of(next()?)? as u16),
            Ty::S32 => Val::S32(i32_of(next()?)?),
            Ty::U32 => Val::U32(i32_of(next()?)? as u32),
            Ty::S64 | Ty::U64 => match next()? {
                W::I64(x) if *t == Ty::S64 => Val::S64(x),
                W::I64(x) => Val::U64(x as u64),
                _ => return trap("a value not of its type"),
            },
            Ty::F32 => match next()? {
                W::F32(x) => Val::F32(x.to_float()),
                _ => return trap("a value not of its type"),
            },
            Ty::F64 => match next()? {
                W::F64(x) => Val::F64(x.to_float()),
                _ => return trap("a value not of its type"),
            },
            Ty::Char => Self::char(i32_of(next()?)? as u32)?,
            Ty::String => {
                let (p, l) = (i32_of(next()?)? as u32, i32_of(next()?)? as u32);
                self.string(p, l)?
            }
            Ty::List(e) => {
                let (p, l) = (i32_of(next()?)? as u32, i32_of(next()?)? as u32);
                self.list(e, p, l)?
            }
            Ty::Flags(n) => Val::Flags(i32_of(next()?)? as u32 & mask(n.len())),
            Ty::Own(_) | Ty::Borrow(_) => {
                let h = i32_of(next()?)? as u32;
                self.handle(t, h)?
            }
            t => {
                if let Some(fs) = t.fields() {
                    self.spend(fs.len() as u64 * VAL_COST)?;
                    let mut out = Vec::with_capacity(fs.len());
                    for f in fs {
                        out.push(self.flat(f, vals)?);
                    }
                    return Ok(Val::Record(out));
                }
                let cs = t.cases().unwrap_or(Cases::Enum(0));
                let n = i32_of(next()?)? as u32;
                let slots = joined(&cs);
                let got: Vec<W> = (0..slots.len()).map(|_| next()).collect::<R<_>>()?;
                let Some(c) = cs.get(n as usize) else {
                    return trap("a case that is not one");
                };
                let payload = match c {
                    Some(c) => {
                        let mut want = Vec::new();
                        c.flat(&mut want);
                        let vs: Vec<W> = want.iter().zip(&got).map(|(w, g)| narrow(g, *w)).collect::<R<_>>()?;
                        self.spend(VAL_COST)?;
                        Some(Box::new(self.flat(c, &mut vs.iter())?))
                    }
                    None => None,
                };
                Val::Variant(n, payload)
            }
        })
    }
}

fn mask(n: usize) -> u32 {
    if n >= 32 { u32::MAX } else { (1u32 << n) - 1 }
}

/// A joined slot read as the case's own type.
fn narrow(have: &W, want: ValType) -> R<W> {
    Ok(match (have, want) {
        (W::I32(_), ValType::I32) | (W::I64(_), ValType::I64) | (W::F32(_), ValType::F32) | (W::F64(_), ValType::F64) => have.clone(),
        (W::I64(x), ValType::I32) => W::I32(*x as i32),
        (W::I32(x), ValType::F32) => W::F32(F32::from_bits(*x as u32)),
        (W::I64(x), ValType::F32) => W::F32(F32::from_bits(*x as u32)),
        (W::I64(x), ValType::F64) => W::F64(F64::from_bits(*x as u64)),
        _ => return trap("a value not of its type"),
    })
}

/// A case's own value widened to its joined slot.
fn widen(have: W, want: ValType) -> W {
    match (have, want) {
        (W::I32(x), ValType::I64) => W::I64(i64::from(x as u32)),
        (W::F32(x), ValType::I32) => W::I32(x.to_bits() as i32),
        (W::F32(x), ValType::I64) => W::I64(i64::from(x.to_bits())),
        (W::F64(x), ValType::I64) => W::I64(x.to_bits() as i64),
        (h, _) => h,
    }
}

fn zero(t: ValType) -> W {
    match t {
        ValType::I64 => W::I64(0),
        ValType::F32 => W::F32(F32::from_bits(0)),
        ValType::F64 => W::F64(F64::from_bits(0)),
        _ => W::I32(0),
    }
}

/// The plugin's side when the host writes into it.
pub(super) trait Guest {
    /// Memory from the plugin's `cabi_realloc`, checked to lie in its memory and be aligned.
    fn alloc(&mut self, align: u32, size: u32) -> R<u32>;
    fn write(&mut self, at: u32, bytes: &[u8]) -> R<()>;
    /// A new handle of `res` for the host's `rep`.
    fn own(&mut self, res: u32, rep: u32) -> R<u32>;
    /// Whether the plugin itself defines resource `res`.
    fn local(&self, res: u32) -> bool;
}

fn mismatch<T>() -> R<T> {
    trap("a value not of its type")
}

fn list_of(g: &mut dyn Guest, e: &Ty, v: &Val) -> R<(u32, u32)> {
    let (size, align) = (e.size(), e.align());
    match v {
        Val::Bytes(b) if *e == Ty::U8 => {
            let len = u32::try_from(b.len()).or_else(|_| trap("a list too long"))?;
            let p = g.alloc(1, len)?;
            g.write(p, b)?;
            Ok((p, len))
        }
        Val::List(xs) => {
            let len = u32::try_from(xs.len()).or_else(|_| trap("a list too long"))?;
            let p = g.alloc(align, len.checked_mul(size).ok_or_else(|| Fault::Trap("a list too long".into()))?)?;
            for (i, x) in xs.iter().enumerate() {
                store(g, e, x, p + i as u32 * size)?;
            }
            Ok((p, len))
        }
        _ => mismatch(),
    }
}

fn string_of(g: &mut dyn Guest, s: &str) -> R<(u32, u32)> {
    let len = u32::try_from(s.len()).or_else(|_| trap("a string too long"))?;
    let p = g.alloc(1, len)?;
    g.write(p, s.as_bytes())?;
    Ok((p, len))
}

fn handle_of(g: &mut dyn Guest, t: &Ty, v: &Val) -> R<u32> {
    match (t, v) {
        (Ty::Own(r), Val::Own(rep)) if !g.local(*r) => g.own(*r, *rep),
        (Ty::Borrow(r), Val::Borrow(rep)) if g.local(*r) => Ok(*rep),
        _ => mismatch(),
    }
}

/// Writes `v` of type `t` at `at`.
/// `at + by`, a place in the plugin's memory: one past its 4 GiB is a fault, not a wrap to low
/// memory.
fn past(at: u32, by: u32) -> R<u32> {
    at.checked_add(by).map_or_else(|| trap("a pointer out of the plugin's memory"), Ok)
}

pub(super) fn store(g: &mut dyn Guest, t: &Ty, v: &Val, at: u32) -> R<()> {
    let le = |g: &mut dyn Guest, x: u64, n: usize| g.write(at, &x.to_le_bytes()[..n]);
    match (t, v) {
        (Ty::Bool, Val::Bool(b)) => le(g, u64::from(*b), 1),
        (Ty::S8, Val::S8(x)) => le(g, *x as u64, 1),
        (Ty::U8, Val::U8(x)) => le(g, u64::from(*x), 1),
        (Ty::S16, Val::S16(x)) => le(g, *x as u64, 2),
        (Ty::U16, Val::U16(x)) => le(g, u64::from(*x), 2),
        (Ty::S32, Val::S32(x)) => le(g, *x as u64, 4),
        (Ty::U32, Val::U32(x)) => le(g, u64::from(*x), 4),
        (Ty::S64, Val::S64(x)) => le(g, *x as u64, 8),
        (Ty::U64, Val::U64(x)) => le(g, *x, 8),
        (Ty::F32, Val::F32(x)) => le(g, u64::from(x.to_bits()), 4),
        (Ty::F64, Val::F64(x)) => le(g, x.to_bits(), 8),
        (Ty::Char, Val::Char(c)) => le(g, u64::from(*c as u32), 4),
        (Ty::Flags(n), Val::Flags(x)) => le(g, u64::from(*x), flags_size(n.len()) as usize),
        (Ty::String, Val::String(s)) => {
            let (p, l) = string_of(g, s)?;
            le(g, u64::from(p) | u64::from(l) << 32, 8)
        }
        (Ty::List(e), v) => {
            let (p, l) = list_of(g, e, v)?;
            le(g, u64::from(p) | u64::from(l) << 32, 8)
        }
        (Ty::Own(_) | Ty::Borrow(_), v) => {
            let h = handle_of(g, t, v)?;
            le(g, u64::from(h), 4)
        }
        (t, Val::Record(xs)) => {
            let fs = t.fields().map_or_else(mismatch, Ok)?;
            if fs.len() != xs.len() {
                return mismatch();
            }
            let mut off = 0;
            for (f, x) in fs.into_iter().zip(xs) {
                off = align_to(off, f.align());
                store(g, f, x, past(at, off)?)?;
                off += f.size();
            }
            Ok(())
        }
        (t, Val::Variant(n, p)) => {
            let cs = t.cases().map_or_else(mismatch, Ok)?;
            let Some(c) = cs.get(*n as usize) else { return mismatch() };
            le(g, u64::from(*n), disc_size(cs.len()) as usize)?;
            match (c, p) {
                (Some(c), Some(p)) => store(g, c, p, past(at, Ty::payload_at(&cs))?),
                (None, None) => Ok(()),
                _ => mismatch(),
            }
        }
        _ => mismatch(),
    }
}

/// `v` of type `t` as flat core values, onto `out`.
pub(super) fn lower(g: &mut dyn Guest, t: &Ty, v: &Val, out: &mut Vec<W>) -> R<()> {
    match (t, v) {
        (Ty::Bool, Val::Bool(b)) => out.push(W::I32(i32::from(*b))),
        (Ty::S8, Val::S8(x)) => out.push(W::I32(i32::from(*x))),
        (Ty::U8, Val::U8(x)) => out.push(W::I32(i32::from(*x))),
        (Ty::S16, Val::S16(x)) => out.push(W::I32(i32::from(*x))),
        (Ty::U16, Val::U16(x)) => out.push(W::I32(i32::from(*x))),
        (Ty::S32, Val::S32(x)) => out.push(W::I32(*x)),
        (Ty::U32, Val::U32(x)) => out.push(W::I32(*x as i32)),
        (Ty::S64, Val::S64(x)) => out.push(W::I64(*x)),
        (Ty::U64, Val::U64(x)) => out.push(W::I64(*x as i64)),
        (Ty::F32, Val::F32(x)) => out.push(W::F32(F32::from_float(*x))),
        (Ty::F64, Val::F64(x)) => out.push(W::F64(F64::from_float(*x))),
        (Ty::Char, Val::Char(c)) => out.push(W::I32(*c as i32)),
        (Ty::Flags(_), Val::Flags(x)) => out.push(W::I32(*x as i32)),
        (Ty::String, Val::String(s)) => {
            let (p, l) = string_of(g, s)?;
            out.extend([W::I32(p as i32), W::I32(l as i32)]);
        }
        (Ty::List(e), v) => {
            let (p, l) = list_of(g, e, v)?;
            out.extend([W::I32(p as i32), W::I32(l as i32)]);
        }
        (Ty::Own(_) | Ty::Borrow(_), v) => {
            let h = handle_of(g, t, v)?;
            out.push(W::I32(h as i32));
        }
        (t, Val::Record(xs)) => {
            let fs = t.fields().map_or_else(mismatch, Ok)?;
            if fs.len() != xs.len() {
                return mismatch();
            }
            for (f, x) in fs.into_iter().zip(xs) {
                lower(g, f, x, out)?;
            }
        }
        (t, Val::Variant(n, p)) => {
            let cs = t.cases().map_or_else(mismatch, Ok)?;
            let Some(c) = cs.get(*n as usize) else { return mismatch() };
            out.push(W::I32(*n as i32));
            let slots = joined(&cs);
            let mut mine = Vec::new();
            match (c, p) {
                (Some(c), Some(p)) => lower(g, c, p, &mut mine)?,
                (None, None) => {}
                _ => return mismatch(),
            }
            let n = mine.len();
            out.extend(mine.into_iter().zip(&slots).map(|(m, s)| widen(m, *s)));
            out.extend(slots[n..].iter().map(|s| zero(*s)));
        }
        _ => return mismatch(),
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A guest over a plain buffer: allocations at its end.
    struct Buf(Vec<u8>, Handles);

    impl Guest for Buf {
        fn alloc(&mut self, align: u32, size: u32) -> R<u32> {
            let at = align_to(self.0.len() as u32, align);
            self.0.resize((at + size) as usize, 0);
            Ok(at)
        }
        fn write(&mut self, at: u32, bytes: &[u8]) -> R<()> {
            self.0[at as usize..at as usize + bytes.len()].copy_from_slice(bytes);
            Ok(())
        }
        fn own(&mut self, res: u32, rep: u32) -> R<u32> {
            self.1.add(res, rep)
        }
        fn local(&self, res: u32) -> bool {
            res == 0
        }
    }

    fn view_like() -> Ty {
        let span = Ty::Record(vec![("text".into(), Ty::String), ("role".into(), Ty::Enum(vec!["a".into(), "b".into()])), ("link".into(), Ty::Option(Box::new(Ty::String)))]);
        let count = Ty::Variant(vec![("exact".into(), Some(Ty::U64)), ("at-least".into(), Some(Ty::U64))]);
        let target = Ty::Variant(vec![("row".into(), Some(Ty::U64)), ("cell".into(), Some(Ty::Tuple(vec![Ty::U32, Ty::U32]))), ("f".into(), Some(Ty::F32)), ("none".into(), None)]);
        Ty::Record(vec![
            ("lines".into(), Ty::List(Box::new(Ty::List(Box::new(span))))),
            ("count".into(), count),
            ("target".into(), target),
            ("bytes".into(), Ty::List(Box::new(Ty::U8))),
            ("busy".into(), Ty::Bool),
            ("marks".into(), Ty::Flags(vec!["x".into(), "y".into(), "z".into()])),
            ("own".into(), Ty::Own(1)),
            ("res".into(), Ty::Result(None, Some(Box::new(Ty::String)))),
        ])
    }

    fn value() -> Val {
        let span = |t: &str, l: Option<&str>| Val::Record(vec![Val::String(t.into()), Val::Variant(1, None), l.map_or(Val::none(), |l| Val::some(Val::String(l.into())))]);
        Val::Record(vec![
            Val::List(vec![Val::List(vec![span("ab", None), span("ü", Some("x"))]), Val::List(vec![])]),
            Val::case(1, Some(Val::U64(7))),
            Val::case(1, Some(Val::Record(vec![Val::U32(3), Val::U32(u32::MAX)]))),
            Val::Bytes(vec![1, 2, 3]),
            Val::Bool(true),
            Val::Flags(0b101),
            Val::Own(9),
            Val::err(Some(Val::String("no".into()))),
        ])
    }

    /// What is stored or flattened comes back as it was, through memory and through core values.
    #[test]
    fn values_come_back_through_memory_and_flat() {
        let t = view_like();
        let mut g = Buf(vec![0; 8], Handles::default());
        let at = g.alloc(t.align(), t.size()).unwrap();
        store(&mut g, &t, &value(), at).unwrap();
        let mut flat = Vec::new();
        lower(&mut g, &t, &value(), &mut flat).unwrap();
        let mut types = Vec::new();
        t.flat(&mut types);
        assert_eq!(flat.len(), types.len());
        assert!(flat.iter().zip(&types).all(|(v, t)| v.ty() == *t));
        let Buf(mem, mut handles) = g;
        let mut budget = 1 << 20;
        let from_memory = Lift { mem: &mem, handles: &mut handles, budget: &mut budget }.load(&t, at).unwrap();
        assert_eq!(from_memory, value());
        let from_flat = Lift { mem: &mem, handles: &mut handles, budget: &mut budget }.flat(&t, &mut flat.iter()).unwrap();
        assert_eq!(from_flat, value());
        // Each handle is taken once: the plugin cannot hand the host the same one twice.
        assert!(Lift { mem: &mem, handles: &mut handles, budget: &mut budget }.load(&t, at).is_err());
    }

    #[test]
    fn what_the_plugin_gives_is_checked() {
        let mut h = Handles::default();
        let mut budget = 100;
        let mem = [0xff, 0xfe, 0, 0, 0, 0, 0, 0, 1, 0, 0, 0, 2, 0, 0, 0];
        let mut l = Lift { mem: &mem, handles: &mut h, budget: &mut budget };
        // Not UTF-8; past the memory's end; a case that is not one; misaligned.
        assert!(matches!(l.flat(&Ty::String, &mut [W::I32(0), W::I32(2)].iter()), Err(Fault::Trap(m)) if m.contains("UTF-8")));
        assert!(l.flat(&Ty::String, &mut [W::I32(10), W::I32(7)].iter()).is_err());
        assert!(l.flat(&Ty::Option(Box::new(Ty::U32)), &mut [W::I32(2), W::I32(0)].iter()).is_err());
        assert!(l.load(&Ty::U32, 2).is_err());
        assert!(l.flat(&Ty::List(Box::new(Ty::U32)), &mut [W::I32(2), W::I32(1)].iter()).is_err());
        // Past the budget.
        let mut small = 3;
        let mut l = Lift { mem: &mem, handles: &mut h, budget: &mut small };
        assert!(matches!(l.flat(&Ty::List(Box::new(Ty::U8)), &mut [W::I32(0), W::I32(4)].iter()), Err(Fault::Budget)));
    }

    /// The layouts the canonical ABI gives, as wit-bindgen lays them out.
    /// A list of items of no size takes no memory in the plugin: it is charged for the values
    /// the host would make of it, so a long one stops at the budget.
    #[test]
    fn a_list_of_items_of_no_size_is_capped_by_what_the_host_makes() {
        let mut mem = vec![0u8; 8];
        let n: u32 = 10_000_000;
        mem[4..8].copy_from_slice(&n.to_le_bytes());
        let t = Ty::List(Box::new(Ty::Tuple(vec![])));
        let (mut handles, mut budget) = (Handles::default(), 64u64 << 20);
        let got = Lift { mem: &mem, handles: &mut handles, budget: &mut budget }.load(&t, 0);
        assert!(matches!(got, Err(Fault::Budget)));
        // Within the budget it comes through, every item.
        mem[4..8].copy_from_slice(&1000u32.to_le_bytes());
        let mut budget = 64u64 << 20;
        let got = Lift { mem: &mem, handles: &mut handles, budget: &mut budget }.load(&t, 0);
        assert!(matches!(got, Ok(Val::List(v)) if v.len() == 1000));
    }

    /// Records and tuples of empty fields take no room in the plugin's memory either: each
    /// value the host makes of them is charged, so a deep, wide one stops at the budget.
    #[test]
    fn a_deep_record_of_items_of_no_size_is_capped_by_what_the_host_makes() {
        let mut t = Ty::Tuple(vec![]);
        for _ in 0..5 {
            t = Ty::Tuple(vec![t; 8]);
        }
        assert_eq!(t.size(), 0);
        // 37,449 values; the budget holds a twentieth of them.
        let small = 2_000 * VAL_COST;
        let mem = vec![0u8; 8];
        let (mut handles, mut budget) = (Handles::default(), small);
        let got = Lift { mem: &mem, handles: &mut handles, budget: &mut budget }.load(&t, 0);
        assert!(matches!(got, Err(Fault::Budget)));
        // In flat values too: they hold none.
        let mut budget = small;
        let got = Lift { mem: &mem, handles: &mut handles, budget: &mut budget }.flat(&t, &mut [].iter());
        assert!(matches!(got, Err(Fault::Budget)));
    }

    #[test]
    fn layouts_are_the_canonical_ones() {
        let option_u64 = Ty::Option(Box::new(Ty::U64));
        assert_eq!((option_u64.size(), option_u64.align(), option_u64.flat_len()), (16, 8, 2));
        let bytes = Ty::Option(Box::new(Ty::List(Box::new(Ty::U8))));
        assert_eq!((bytes.size(), bytes.align(), bytes.flat_len()), (12, 4, 3));
        let r = Ty::Result(Some(Box::new(Ty::Tuple(vec![Ty::String, Ty::Option(Box::new(Ty::U64))]))), Some(Box::new(Ty::String)));
        assert_eq!((r.size(), r.align()), (32, 8));
        let mut f = Vec::new();
        Ty::Variant(vec![("a".into(), Some(Ty::F32)), ("b".into(), Some(Ty::U64))]).flat(&mut f);
        assert_eq!(f, [ValType::I32, ValType::I64]);
    }
}

