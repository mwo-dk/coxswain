//! The contract's types (`wit/preview.wit`, interface `types`) as both engines hand them over.
//! Where wasmtime runs plugins they are its bindgen's; where it does not (OpenBSD, NetBSD) the
//! same types are written out here. Each also converts to and from the wasmi engine's values
//! (`cabi::Val`), with its type (`Abi::ty`), which a wasmtime system has in its tests only: there
//! the compiler holds this list to bindgen's, field by field, so the two cannot drift apart.

#[cfg(any(test, not(wasmtime)))]
use super::cabi::{Ty, Val};

#[cfg(wasmtime)]
pub use super::wasm::bindings::coxswain::preview::types::*;

/// A contract type in the wasmi engine.
#[cfg(any(test, not(wasmtime)))]
pub(super) trait Abi: Sized {
    fn ty() -> Ty;
    fn lift(v: Val) -> Result<Self, String>;
    fn lower(&self) -> Val;
    fn lift_list(v: Val) -> Result<Vec<Self>, String> {
        match v {
            Val::List(xs) => xs.into_iter().map(Self::lift).collect(),
            _ => Err(wrong()),
        }
    }
    fn lower_list(xs: &[Self]) -> Val {
        Val::List(xs.iter().map(Abi::lower).collect())
    }
}

#[cfg(any(test, not(wasmtime)))]
fn wrong() -> String {
    "a value not of the contract's type".into()
}

/// `at_least` or `AtLeast` as the contract spells it: `at-least`.
#[cfg(any(test, not(wasmtime)))]
pub(super) fn kebab(rust: &str) -> String {
    let mut out = String::new();
    for (i, c) in rust.chars().enumerate() {
        if c == '_' {
            out.push('-');
        } else if c.is_ascii_uppercase() && i > 0 && !rust.chars().all(|c| c.is_ascii_uppercase() || c == '_') {
            out.push('-');
            out.push(c.to_ascii_lowercase());
        } else {
            out.push(c.to_ascii_lowercase());
        }
    }
    out
}

#[cfg(any(test, not(wasmtime)))]
macro_rules! prim {
    ($($t:ty => $ty:ident),*) => {$(
        #[cfg(any(test, not(wasmtime)))]
        impl Abi for $t {
            fn ty() -> Ty {
                Ty::$ty
            }
            fn lift(v: Val) -> Result<Self, String> {
                match v {
                    Val::$ty(x) => Ok(x),
                    _ => Err(wrong()),
                }
            }
            fn lower(&self) -> Val {
                Val::$ty(self.clone())
            }
        }
    )*};
}
#[cfg(any(test, not(wasmtime)))]
prim!(bool => Bool, u32 => U32, u64 => U64, i64 => S64, String => String);

#[cfg(any(test, not(wasmtime)))]
impl Abi for u8 {
    fn ty() -> Ty {
        Ty::U8
    }
    fn lift(v: Val) -> Result<Self, String> {
        match v {
            Val::U8(x) => Ok(x),
            _ => Err(wrong()),
        }
    }
    fn lower(&self) -> Val {
        Val::U8(*self)
    }
    fn lift_list(v: Val) -> Result<Vec<u8>, String> {
        match v {
            Val::Bytes(b) => Ok(b),
            _ => Err(wrong()),
        }
    }
    fn lower_list(xs: &[u8]) -> Val {
        Val::Bytes(xs.to_vec())
    }
}

#[cfg(any(test, not(wasmtime)))]
impl<T: Abi> Abi for Vec<T> {
    fn ty() -> Ty {
        Ty::List(Box::new(T::ty()))
    }
    fn lift(v: Val) -> Result<Self, String> {
        T::lift_list(v)
    }
    fn lower(&self) -> Val {
        T::lower_list(self)
    }
}

#[cfg(any(test, not(wasmtime)))]
impl<T: Abi> Abi for Option<T> {
    fn ty() -> Ty {
        Ty::Option(Box::new(T::ty()))
    }
    fn lift(v: Val) -> Result<Self, String> {
        match v {
            Val::Variant(0, None) => Ok(None),
            Val::Variant(1, Some(x)) => T::lift(*x).map(Some),
            _ => Err(wrong()),
        }
    }
    fn lower(&self) -> Val {
        self.as_ref().map_or(Val::none(), |x| Val::some(x.lower()))
    }
}

#[cfg(any(test, not(wasmtime)))]
impl<T: Abi, E: Abi> Abi for Result<T, E> {
    fn ty() -> Ty {
        Ty::Result(Some(Box::new(T::ty())), Some(Box::new(E::ty())))
    }
    fn lift(v: Val) -> Result<Self, String> {
        match v {
            Val::Variant(0, Some(x)) => T::lift(*x).map(Ok),
            Val::Variant(1, Some(x)) => E::lift(*x).map(Err),
            _ => Err(wrong()),
        }
    }
    fn lower(&self) -> Val {
        match self {
            Ok(x) => Val::ok(Some(x.lower())),
            Err(e) => Val::err(Some(e.lower())),
        }
    }
}

#[cfg(any(test, not(wasmtime)))]
macro_rules! tuple {
    ($($t:ident $i:tt),*) => {
        #[cfg(any(test, not(wasmtime)))]
        impl<$($t: Abi),*> Abi for ($($t,)*) {
            fn ty() -> Ty {
                Ty::Tuple(vec![$($t::ty()),*])
            }
            fn lift(v: Val) -> Result<Self, String> {
                let Val::Record(xs) = v else { return Err(wrong()) };
                let mut it = xs.into_iter();
                let t = ($($t::lift(it.next().ok_or_else(wrong)?)?,)*);
                if it.next().is_some() {
                    return Err(wrong());
                }
                Ok(t)
            }
            fn lower(&self) -> Val {
                Val::Record(vec![$(self.$i.lower()),*])
            }
        }
    };
}
#[cfg(any(test, not(wasmtime)))]
tuple!(A 0, B 1);
#[cfg(any(test, not(wasmtime)))]
tuple!(A 0, B 1, C 2);

/// The contract's types, each once: its definition where bindgen gives none, its `Abi`.
macro_rules! contract {
    () => {};
    (record $name:ident { $($f:ident: $t:ty),* $(,)? } $($rest:tt)*) => {
        #[cfg(not(wasmtime))]
        #[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
        pub struct $name { $(pub $f: $t),* }
        #[cfg(any(test, not(wasmtime)))]
        impl Abi for $name {
            fn ty() -> Ty {
                Ty::Record(vec![$((kebab(stringify!($f)), <$t as Abi>::ty())),*])
            }
            fn lift(v: Val) -> Result<Self, String> {
                let Val::Record(xs) = v else { return Err(wrong()) };
                let mut it = xs.into_iter();
                let r = $name { $($f: <$t as Abi>::lift(it.next().ok_or_else(wrong)?)?),* };
                if it.next().is_some() {
                    return Err(wrong());
                }
                Ok(r)
            }
            fn lower(&self) -> Val {
                Val::Record(vec![$(self.$f.lower()),*])
            }
        }
        contract!($($rest)*);
    };
    (variant $name:ident { $($case:ident $(($t:ty))?),* $(,)? } $($rest:tt)*) => {
        #[cfg(not(wasmtime))]
        #[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
        pub enum $name { $($case $(($t))?),* }
        #[cfg(any(test, not(wasmtime)))]
        impl Abi for $name {
            fn ty() -> Ty {
                Ty::Variant(vec![$((kebab(stringify!($case)), contract!(@ty $($t)?))),*])
            }
            #[allow(unused_assignments)]
            fn lift(v: Val) -> Result<Self, String> {
                let Val::Variant(n, p) = v else { return Err(wrong()) };
                let mut i = 0;
                $(
                    if n == i {
                        return contract!(@make $name $case p $($t)?);
                    }
                    i += 1;
                )*
                Err(wrong())
            }
            #[allow(unused_assignments)]
            fn lower(&self) -> Val {
                let mut i = 0;
                $(
                    if let Some(p) = contract!(@take self $name $case $($t)?) {
                        return Val::Variant(i, p.map(Box::new));
                    }
                    i += 1;
                )*
                unreachable!()
            }
        }
        contract!($($rest)*);
    };
    (enum $name:ident { $($case:ident),* $(,)? } $($rest:tt)*) => {
        #[cfg(not(wasmtime))]
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
        pub enum $name { $($case),* }
        #[cfg(any(test, not(wasmtime)))]
        impl Abi for $name {
            fn ty() -> Ty {
                Ty::Enum(vec![$(kebab(stringify!($case))),*])
            }
            fn lift(v: Val) -> Result<Self, String> {
                match v {
                    Val::Variant(n, None) => [$($name::$case),*].get(n as usize).copied().ok_or_else(wrong),
                    _ => Err(wrong()),
                }
            }
            fn lower(&self) -> Val {
                let n = [$($name::$case),*].iter().position(|c| c == self).unwrap_or(0);
                Val::Variant(n as u32, None)
            }
        }
        contract!($($rest)*);
    };
    (flags $name:ident { $($flag:ident),* $(,)? } $($rest:tt)*) => {
        #[cfg(not(wasmtime))]
        #[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
        pub struct $name(u32);
        #[cfg(not(wasmtime))]
        #[allow(non_upper_case_globals, dead_code)]
        impl $name {
            contract!(@consts 0, $($flag),*);
            pub fn empty() -> Self {
                Self(0)
            }
            pub fn contains(&self, other: Self) -> bool {
                self.0 & other.0 == other.0
            }
        }
        #[cfg(not(wasmtime))]
        impl std::ops::BitOr for $name {
            type Output = $name;
            fn bitor(self, rhs: $name) -> $name {
                $name(self.0 | rhs.0)
            }
        }
        #[cfg(not(wasmtime))]
        impl std::ops::BitOrAssign for $name {
            fn bitor_assign(&mut self, rhs: $name) {
                self.0 |= rhs.0
            }
        }
        #[cfg(any(test, not(wasmtime)))]
        impl Abi for $name {
            fn ty() -> Ty {
                Ty::Flags(vec![$(kebab(stringify!($flag))),*])
            }
            fn lift(v: Val) -> Result<Self, String> {
                let Val::Flags(bits) = v else { return Err(wrong()) };
                let mut out = $name::empty();
                for (i, f) in [$($name::$flag),*].into_iter().enumerate() {
                    if bits & 1 << i != 0 {
                        out |= f;
                    }
                }
                Ok(out)
            }
            fn lower(&self) -> Val {
                let mut bits = 0;
                for (i, f) in [$($name::$flag),*].into_iter().enumerate() {
                    if self.contains(f) {
                        bits |= 1 << i;
                    }
                }
                Val::Flags(bits)
            }
        }
        contract!($($rest)*);
    };
    (@consts $n:expr, $flag:ident $(, $more:ident)*) => {
        pub const $flag: Self = Self(1 << $n);
        contract!(@consts $n + 1, $($more),*);
    };
    (@consts $n:expr,) => {};
    (@ty) => { None };
    (@ty $t:ty) => { Some(<$t as Abi>::ty()) };
    (@make $name:ident $case:ident $p:ident) => {
        match $p {
            None => Ok($name::$case),
            Some(_) => Err(wrong()),
        }
    };
    (@make $name:ident $case:ident $p:ident $t:ty) => {
        match $p {
            Some(x) => <$t as Abi>::lift(*x).map($name::$case),
            None => Err(wrong()),
        }
    };
    (@take $s:ident $name:ident $case:ident) => {
        match $s {
            $name::$case => Some(None),
            #[allow(unreachable_patterns)]
            _ => None,
        }
    };
    (@take $s:ident $name:ident $case:ident $t:ty) => {
        match $s {
            $name::$case(x) => Some(Some(x.lower())),
            #[allow(unreachable_patterns)]
            _ => None,
        }
    };
}

// Copy where bindgen makes them so, as the host's code counts on it.
#[cfg(not(wasmtime))]
impl Copy for Range {}
#[cfg(not(wasmtime))]
impl Copy for Want {}
#[cfg(not(wasmtime))]
pub type Line = Vec<Span>;

contract! {
    enum App { Terminal, Desktop }
    enum Kind { Blocks, Web }
    record Offer { app: App, kinds: Vec<Kind>, language: String, width: u32, height: u32 }
    record Range { start: u64, end: u64 }
    variant Count { Exact(u64), AtLeast(u64) }
    enum Role { Plain, Heading, Dim, Strong, Emphasis, Code, Link, Keyword, String, Number, Comment, Added, Removed, Changed, Match, Warning, Error }
    record Span { text: String, role: Role, link: Option<String> }
    record Field { name: String, value: String, role: Role }
    variant Target { Row(u64), Node(u64), Cell((u32, u32)), Item(u64), Region(u32), Span((u64, u32)) }
    flags Marks { SELECTED, TARGET, LAST, ALERT, HIT, PICKABLE }
    record Marked { target: Target, marks: Marks }
    record TextBlock { lines: Count, language: String, wrap: bool, header: Option<String> }
    record BytesBlock { file: u32, range: Range }
    record TableBlock { columns: Vec<String>, rows: Count, sorted: Option<(u32, bool)>, query: Option<String> }
    record TreeBlock { columns: Vec<String>, roots: Count, sorted: Option<(u32, bool)> }
    variant PictureSource { Tiles(Option<u32>), File((u32, Range, String)) }
    record PictureBlock { width: u32, height: u32, source: PictureSource, alt: String, regions: Vec<Region> }
    record Region { x: u32, y: u32, width: u32, height: u32, tip: String }
    record PagerBlock { pages: Count, current: u64 }
    record TimelineBlock { steps: Count, current: u64 }
    enum GridOn { Cells, Points }
    enum GridKeys { Cursor, Step }
    record GridBlock { on: GridOn, keys: GridKeys, columns: u32, rows: u32, cells: Vec<Cell>, column_labels: Vec<String>, row_labels: Vec<String>, arrows: Vec<((u32, u32), (u32, u32))> }
    record Cell { symbol: String, marks: Marks }
    record ButtonsBlock { buttons: Vec<Button> }
    record Button { id: String, label: String, key: String, enabled: bool, prompt: String, value: String, tip: String }
    record ChoiceBlock { id: String, label: String, options: Vec<String>, chosen: u32 }
    record MediaBlock { file: u32, range: Range, mime: String, alt: String }
    record TabsBlock { labels: Vec<String>, children: Vec<u32>, shown: u32 }
    record SplitBlock { across: bool, children: Vec<u32>, shares: Vec<u8> }
    record WebBlock { entry: String, serves: Vec<(u32, Range)> }
    variant Block { Note(Vec<Vec<Span>>), Fields(Vec<Field>), Text(TextBlock), Bytes(BytesBlock), Table(TableBlock), Tree(TreeBlock), Picture(PictureBlock), Pager(PagerBlock), Timeline(TimelineBlock), Grid(GridBlock), Buttons(ButtonsBlock), Choice(ChoiceBlock), Media(MediaBlock), Tabs(TabsBlock), Split(SplitBlock), Web(WebBlock) }
    record Placed { id: u32, revision: u32, block: Block }
    record Ask { question: String, options: Vec<String> }
    record View { title: String, blocks: Vec<Placed>, focus: Option<(u32, Target)>, busy: bool, ask: Option<Ask>, status: String, state: Vec<u8> }
    variant Want { Lines(Range), Rows(Range), Children((Option<u64>, Range)), Tile((u32, u32, u32)), Page(u64), Hits(Range) }
    record Node { id: u64, label: Vec<Span>, cells: Vec<String>, children: Count }
    variant Got { Lines(Vec<Vec<Span>>), Rows(Vec<Vec<Vec<Span>>>), Nodes(Vec<Node>), Tile(Vec<u8>), Page(View), Hits(Vec<u64>) }
    record Chunk { got: Got, marks: Vec<Marked>, numbers: Vec<u64> }
    variant Step { By(i64), First, Last, Aside(i64) }
    variant Event { Pick((u32, Target)), Press((String, Option<String>)), Choose((String, u32)), Answer(Option<u32>), Step((u32, Step)), Sort((u32, u32, bool)), Query((Option<u32>, String)), Follow(String), Picked(Option<u32>), Tick, Message(String) }
    variant Change { NewFile((String, u64)), Append(u64), Splice((Range, u64)), Whole(u64) }
    record Proposal { summary: String, change: Change }
    variant Next { View(View), Same, Propose(Proposal), PickFile(String), Reply(String), Switch(Kind) }
}

/// Marks are flags, which take no derives: their serde form, in either engine, is the names of the
/// marks set, as a list (`program`'s JSON).
mod marks {
    use super::Marks;

    const NAMES: [(&str, Marks); 6] = [
        ("Selected", Marks::SELECTED),
        ("Target", Marks::TARGET),
        ("Last", Marks::LAST),
        ("Alert", Marks::ALERT),
        ("Hit", Marks::HIT),
        ("Pickable", Marks::PICKABLE),
    ];

    /// The names of the marks set, as a list.
    impl serde::Serialize for Marks {
        fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
            s.collect_seq(NAMES.iter().filter(|(_, m)| self.contains(*m)).map(|(n, _)| n))
        }
    }

    impl<'de> serde::Deserialize<'de> for Marks {
        fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Marks, D::Error> {
            let names: Vec<std::borrow::Cow<'de, str>> = serde::Deserialize::deserialize(d)?;
            names.iter().try_fold(Marks::empty(), |all, n| {
                NAMES.iter().find(|(name, _)| name == n).map(|(_, m)| all | *m).ok_or_else(|| serde::de::Error::custom(format!("no mark {n}")))
            })
        }
    }
}

#[cfg(test)]
#[test]
fn names_are_the_contracts() {
    assert_eq!(kebab("at_least"), "at-least");
    assert_eq!(kebab("AtLeast"), "at-least");
    assert_eq!(kebab("PickFile"), "pick-file");
    assert_eq!(kebab("String"), "string");
    assert_eq!(kebab("SELECTED"), "selected");
    assert_eq!(kebab("column_labels"), "column-labels");
}

/// A separate program's JSON is these types' serde form (`program`): bindgen's where wasmtime
/// runs, the ones written out here elsewhere. Both must give it alike, field by field and case
/// by case, so a program speaks the same lines on every system.
#[cfg(test)]
#[test]
fn the_json_a_program_reads_is_the_same_in_either_engine() {
    let view = View {
        title: "t".into(),
        blocks: vec![Placed {
            id: 1,
            revision: 0,
            block: Block::Grid(GridBlock {
                on: GridOn::Cells,
                keys: GridKeys::Step,
                columns: 1,
                rows: 1,
                cells: vec![Cell { symbol: "x".into(), marks: Marks::SELECTED | Marks::HIT }],
                column_labels: vec![],
                row_labels: vec![],
                arrows: vec![((0, 0), (0, 1))],
            }),
        }],
        focus: Some((1, Target::Cell((0, 0)))),
        busy: false,
        ask: None,
        status: String::new(),
        state: vec![7],
    };
    let event = Event::Step((1, Step::Aside(-1)));
    let want = Want::Children((None, Range { start: 0, end: 2 }));
    let json = serde_json::to_string(&(&view, &event, &want, Count::AtLeast(3), Kind::Web)).unwrap();
    assert_eq!(
        json,
        r#"[{"title":"t","blocks":[{"id":1,"revision":0,"block":{"Grid":{"on":"Cells","keys":"Step","columns":1,"rows":1,"cells":[{"symbol":"x","marks":["Selected","Hit"]}],"column_labels":[],"row_labels":[],"arrows":[[[0,0],[0,1]]]}}}],"focus":[1,{"Cell":[0,0]}],"busy":false,"ask":null,"status":"","state":[7]},{"Step":[1,{"Aside":-1}]},{"Children":[null,{"start":0,"end":2}]},{"AtLeast":3},"Web"]"#
    );
    let back: View = serde_json::from_str(&serde_json::to_string(&view).unwrap()).unwrap();
    assert_eq!(serde_json::to_string(&back).unwrap(), serde_json::to_string(&view).unwrap());
}
