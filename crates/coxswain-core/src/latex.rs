//! A simple LaTeX formula written in Unicode, for the terminal app, which draws no formulas:
//! `x^2 \le \sqrt{n}` as `x² ≤ √n`. One that Unicode cannot write plainly (a matrix, an index
//! with no small letter, a command not in the table) has none, and its source is shown instead:
//! never half a formula that reads as another one.

/// Commands that are one sign or a word. Letters with spaces around them are relations and
/// operators.
const SIGNS: &[(&str, &str)] = &[
    ("alpha", "α"), ("beta", "β"), ("gamma", "γ"), ("delta", "δ"), ("epsilon", "ϵ"), ("varepsilon", "ε"), ("zeta", "ζ"), ("eta", "η"),
    ("theta", "θ"), ("vartheta", "ϑ"), ("iota", "ι"), ("kappa", "κ"), ("lambda", "λ"), ("mu", "μ"), ("nu", "ν"), ("xi", "ξ"), ("pi", "π"),
    ("rho", "ρ"), ("varrho", "ϱ"), ("sigma", "σ"), ("varsigma", "ς"), ("tau", "τ"), ("upsilon", "υ"), ("phi", "ϕ"), ("varphi", "φ"),
    ("chi", "χ"), ("psi", "ψ"), ("omega", "ω"), ("Gamma", "Γ"), ("Delta", "Δ"), ("Theta", "Θ"), ("Lambda", "Λ"), ("Xi", "Ξ"), ("Pi", "Π"),
    ("Sigma", "Σ"), ("Upsilon", "Υ"), ("Phi", "Φ"), ("Psi", "Ψ"), ("Omega", "Ω"),
    ("le", " ≤ "), ("leq", " ≤ "), ("ge", " ≥ "), ("geq", " ≥ "), ("ne", " ≠ "), ("neq", " ≠ "), ("ll", " ≪ "), ("gg", " ≫ "),
    ("approx", " ≈ "), ("equiv", " ≡ "), ("sim", " ∼ "), ("simeq", " ≃ "), ("cong", " ≅ "), ("propto", " ∝ "), ("in", " ∈ "),
    ("notin", " ∉ "), ("ni", " ∋ "), ("subset", " ⊂ "), ("subseteq", " ⊆ "), ("supset", " ⊃ "), ("supseteq", " ⊇ "), ("mid", " ∣ "),
    ("parallel", " ∥ "), ("perp", " ⊥ "), ("to", " → "), ("rightarrow", " → "), ("leftarrow", " ← "), ("gets", " ← "),
    ("leftrightarrow", " ↔ "), ("Rightarrow", " ⇒ "), ("Leftarrow", " ⇐ "), ("Leftrightarrow", " ⇔ "), ("implies", " ⇒ "), ("iff", " ⇔ "),
    ("mapsto", " ↦ "), ("pm", " ± "), ("mp", " ∓ "), ("times", " × "), ("div", " ÷ "), ("cdot", " · "), ("ast", "∗"), ("star", "⋆"),
    ("circ", "∘"), ("bullet", "•"), ("cup", " ∪ "), ("cap", " ∩ "), ("setminus", " ∖ "), ("land", " ∧ "), ("wedge", " ∧ "), ("lor", " ∨ "),
    ("vee", " ∨ "), ("oplus", " ⊕ "), ("otimes", " ⊗ "), ("sum", "∑"), ("prod", "∏"), ("int", "∫"), ("iint", "∬"), ("oint", "∮"),
    ("partial", "∂"), ("nabla", "∇"), ("infty", "∞"), ("forall", "∀"), ("exists", "∃"), ("neg", "¬"), ("lnot", "¬"), ("emptyset", "∅"),
    ("varnothing", "∅"), ("ell", "ℓ"), ("hbar", "ℏ"), ("Re", "ℜ"), ("Im", "ℑ"), ("aleph", "ℵ"), ("angle", "∠"), ("degree", "°"),
    ("prime", "′"), ("dots", "…"), ("ldots", "…"), ("cdots", "⋯"), ("vdots", "⋮"), ("langle", "⟨"), ("rangle", "⟩"), ("lfloor", "⌊"),
    ("rfloor", "⌋"), ("lceil", "⌈"), ("rceil", "⌉"), ("lvert", "|"), ("rvert", "|"), ("vert", "|"), ("lVert", "‖"), ("rVert", "‖"),
    ("Vert", "‖"), ("quad", "  "), ("qquad", "    "),
    ("displaystyle", ""), ("textstyle", ""), ("limits", ""), ("nolimits", ""), ("left", ""), ("right", ""), ("big", ""), ("Big", ""),
    ("bigl", ""), ("bigr", ""), ("Bigl", ""), ("Bigr", ""),
];

/// Functions, written as their names.
const WORDS: &[&str] = &[
    "sin", "cos", "tan", "cot", "sec", "csc", "sinh", "cosh", "tanh", "arcsin", "arccos", "arctan", "exp", "log", "ln", "lg", "lim", "max",
    "min", "sup", "inf", "det", "dim", "ker", "gcd", "deg", "arg", "Pr",
];

/// Marks over a letter, as the combining character after it.
const ACCENTS: &[(&str, char)] = &[
    ("hat", '\u{302}'), ("bar", '\u{304}'), ("overline", '\u{305}'), ("vec", '\u{20d7}'), ("dot", '\u{307}'), ("ddot", '\u{308}'), ("tilde", '\u{303}'),
];

const SUPER: (&str, &str) = (
    "0123456789+-−=()abcdefghijklmnoprstuvwxyzABDEGHIJKLMNOPRTUVWαβγδϵθφχ′∗",
    "⁰¹²³⁴⁵⁶⁷⁸⁹⁺⁻⁻⁼⁽⁾ᵃᵇᶜᵈᵉᶠᵍʰⁱʲᵏˡᵐⁿᵒᵖʳˢᵗᵘᵛʷˣʸᶻᴬᴮᴰᴱᴳᴴᴵᴶᴷᴸᴹᴺᴼᴾᴿᵀᵁⱽᵂᵅᵝᵞᵟᵋᶿᵠᵡ′*",
);
const SUB: (&str, &str) = ("0123456789+-−=()aehijklmnoprstuvxβγρφχ", "₀₁₂₃₄₅₆₇₈₉₊₋₋₌₍₎ₐₑₕᵢⱼₖₗₘₙₒₚᵣₛₜᵤᵥₓᵦᵧᵨᵩᵪ");

/// Groups this deep are no simple formula.
const DEEPEST: usize = 12;

/// `tex` (without its `$`) in Unicode on one line, or none when Unicode cannot write it.
pub fn unicode(tex: &str) -> Option<String> {
    let mut p = Parser { rest: tex, depth: 0 };
    let out = p.run(false, false)?;
    let out = out.split_whitespace().collect::<Vec<_>>().join(" ");
    (p.rest.is_empty() && !out.is_empty()).then_some(out)
}

/// What a piece of a formula is to what stands next to it on the line.
#[derive(Clone, Copy, PartialEq)]
enum Is {
    Plain,
    /// The formula's own spaces, which mean nothing in LaTeX, and commands that show nothing.
    Soft,
    /// A space the formula asks for (`\,`).
    Gap,
    /// `a/b`.
    Frac,
    /// `√x`; true with an index before it (`ⁿ√x`), which would be a power of what stands before.
    Root(bool),
    /// A group that a script after it belongs to as a whole.
    Group,
}

struct Atom {
    text: String,
    is: Is,
    sup: bool,
    sub: bool,
}

impl Atom {
    fn new(text: impl Into<String>, is: Is) -> Atom {
        Atom { text: text.into(), is, sup: false, sub: false }
    }

    /// Ready for a script: in brackets when it is more than one thing.
    fn base(&mut self) {
        if matches!(self.is, Is::Frac | Is::Root(_) | Is::Group) {
            self.text = format!("({})", self.text.trim());
            self.is = Is::Plain;
        }
    }
}

/// Next to these a fraction or a root reads as it is meant.
const APART: &str = "+-−=<>≤≥≠≪≫≈≡∼≃≅∝∈∉∋⊂⊆⊃⊇∣⊥→←↔⇒⇐⇔↦±∓×·,;";

struct Parser<'a> {
    rest: &'a str,
    depth: usize,
}

impl Parser<'_> {
    fn next(&mut self) -> Option<char> {
        let c = self.rest.chars().next()?;
        self.rest = &self.rest[c.len_utf8()..];
        Some(c)
    }

    /// To the end, or to the `}` of the group it is in. `open`: something may stand right
    /// before or after it.
    fn run(&mut self, group: bool, open: bool) -> Option<String> {
        let mut out: Vec<Atom> = vec![];
        loop {
            match self.rest.chars().next() {
                None if group => return None,
                None => return Some(joined(&out, open)),
                Some('}') => {
                    self.next();
                    return group.then(|| joined(&out, open));
                }
                Some(c @ ('^' | '_' | '\'')) => {
                    self.next();
                    while out.last().is_some_and(|a| a.is == Is::Soft) {
                        out.pop();
                    }
                    // `{}^2` right after something would read as its power; at the start it is fine.
                    let start = out.len() == usize::from(out.first().is_some_and(|a| a.text.is_empty())) && !group && c != '\'';
                    if start && out.is_empty() {
                        out.push(Atom::new("", Is::Plain));
                    }
                    let base = out.last_mut().filter(|a| a.is != Is::Gap && (start || !a.text.is_empty()))?;
                    // `x^2^3`, `x^2'`: LaTeX has none either.
                    if if c == '_' { base.sub } else { base.sup } {
                        return None;
                    }
                    base.base();
                    if c == '\'' {
                        base.text.push('′');
                        continue;
                    }
                    let arg = self.arg(false)?.text;
                    let base = out.last_mut()?;
                    // 90^\circ is a degree sign, and a prime needs no raising.
                    if c == '^' && arg == "∘" {
                        base.text.push('°');
                    } else {
                        base.text.push_str(&small(arg.trim(), if c == '^' { SUPER } else { SUB })?);
                    }
                    *(if c == '_' { &mut base.sub } else { &mut base.sup }) = true;
                }
                Some(_) => out.push(self.one(true)?),
            }
        }
    }

    /// The next thing: a letter, a group, a command with what it takes.
    fn one(&mut self, open: bool) -> Option<Atom> {
        Some(match self.next()? {
            '{' => {
                self.depth += 1;
                if self.depth > DEEPEST {
                    return None;
                }
                let s = self.run(true, open)?;
                self.depth -= 1;
                group(s)
            }
            '\\' => return self.command(),
            '~' => Atom::new(" ", Is::Gap),
            ' ' => Atom::new(" ", Is::Soft),
            c @ ('=' | '<' | '>') => Atom::new(format!(" {c} "), Is::Plain),
            // Columns, comments, parameters: no simple formula.
            '&' | '%' | '#' | '}' | '^' | '_' | '\'' => return None,
            c => Atom::new(c, Is::Plain),
        })
    }

    /// What a command or `^` takes: a group, or the next thing alone.
    fn arg(&mut self, open: bool) -> Option<Atom> {
        self.rest = self.rest.trim_start();
        // `\frac\frac\frac…`: an argument in an argument without a group.
        self.depth += 1;
        if self.depth > DEEPEST {
            return None;
        }
        let s = self.one(open);
        self.depth -= 1;
        s
    }

    fn command(&mut self) -> Option<Atom> {
        let plain = |s: &str| Atom::new(s, Is::Plain);
        let len = self.rest.bytes().take_while(u8::is_ascii_alphabetic).count();
        if len == 0 {
            return Some(match self.next()? {
                ',' | ';' | ':' | ' ' => Atom::new(" ", Is::Gap),
                '!' => Atom::new("", Is::Soft),
                '|' => plain("‖"),
                c @ ('{' | '}' | '%' | '$' | '#' | '&' | '_') => Atom::new(c, Is::Plain),
                _ => return None,
            });
        }
        let (name, rest) = self.rest.split_at(len);
        // The spaces after a command only end its name.
        self.rest = rest.trim_start();
        if let Some((_, s)) = SIGNS.iter().find(|(n, _)| *n == name) {
            // `\left.` is an end that shows nothing.
            if matches!(name, "left" | "right") && self.rest.starts_with('.') {
                self.next();
            }
            return Some(Atom::new(*s, if s.is_empty() { Is::Soft } else if s.trim().is_empty() { Is::Gap } else { Is::Plain }));
        }
        if WORDS.contains(&name) {
            // `\sin x`, but `\sin(x)` and `\log_2`.
            let gap = self.rest.starts_with(|c: char| c.is_alphanumeric() || c == '\\');
            return Some(Atom::new(format!(" {name}{}", if gap { " " } else { "" }), Is::Plain));
        }
        if let Some((_, mark)) = ACCENTS.iter().find(|(n, _)| *n == name) {
            let s = self.arg(false)?.text;
            let mut c = s.chars();
            return Some(match (c.next(), c.next()) {
                (Some(one), None) => Atom::new(format!("{one}{mark}"), Is::Plain),
                _ => return None,
            });
        }
        Some(match name {
            "frac" | "dfrac" | "tfrac" => {
                let (a, b) = (self.arg(false)?.text, self.arg(false)?.text);
                // `√x/2` could be the root of x/2; `1/√2` is clear.
                let top = if a.contains(['√', '∛', '∜']) { format!("({})", a.trim()) } else { together(&a) };
                Atom::new(format!("{top}/{}", together(&b)), Is::Frac)
            }
            "sqrt" => {
                let root = match self.rest.strip_prefix('[') {
                    None => "√".to_string(),
                    Some(r) => {
                        let (n, rest) = r.split_once(']')?;
                        self.rest = rest;
                        match n.trim() {
                            "2" => "√".into(),
                            "3" => "∛".into(),
                            "4" => "∜".into(),
                            n => format!("{}√", small(n, SUPER)?),
                        }
                    }
                };
                let of = self.arg(false)?.text;
                let of = of.trim();
                // `√x²` would be the root's square.
                let of = if single(of) && !of.ends_with('′') { of.to_string() } else { format!("({of})") };
                Atom::new(format!("{root}{of}"), Is::Root(!root.starts_with(['√', '∛', '∜'])))
            }
            // Words as they stand, their spaces too.
            "text" | "textrm" | "textbf" | "textit" | "mbox" | "operatorname" => {
                let (s, rest) = self.rest.strip_prefix('{')?.split_once('}')?;
                if s.contains(['\\', '{', '$']) {
                    return None;
                }
                self.rest = rest;
                group(s.to_string())
            }
            "mathrm" | "mathbf" | "mathit" | "mathsf" | "boldsymbol" | "mathcal" => self.arg(true)?,
            "mathbb" => plain(match self.arg(false)?.text.as_str() {
                "R" => "ℝ",
                "N" => "ℕ",
                "Z" => "ℤ",
                "Q" => "ℚ",
                "C" => "ℂ",
                "P" => "ℙ",
                "E" => "𝔼",
                _ => return None,
            }),
            _ => return None,
        })
    }
}

/// The pieces on one line: a fraction or a root in brackets where what stands next to it would
/// read as a part of it, or it as a part of that (`(1/2)mv²`, `(√x)y`).
fn joined(all: &[Atom], open: bool) -> String {
    let mut out = String::new();
    for (i, a) in all.iter().enumerate() {
        let before = || all[..i].iter().rev().flat_map(|a| a.text.chars().rev()).find(|c| *c != ' ');
        let after = || all[i + 1..].iter().flat_map(|a| a.text.chars()).find(|c| *c != ' ');
        let apart = |c: Option<char>, ends: &str| c.map_or(!open, |c| APART.contains(c) || ends.contains(c));
        let alone = match a.is {
            Is::Frac | Is::Root(true) => apart(before(), "([{⟨") && apart(after(), ")]}⟩"),
            Is::Root(false) => apart(after(), ")]}⟩"),
            _ => true,
        };
        if alone { out.push_str(&a.text) } else { out.push_str(&format!("({})", a.text)) }
    }
    out
}

/// What was in `{…}`.
fn group(s: String) -> Atom {
    let is = if s.is_empty() || single(&s) { Is::Plain } else { Is::Group };
    Atom::new(s, is)
}

/// One number, or one letter or sign with its marks and small letters below.
fn single(s: &str) -> bool {
    let mut rest = s.chars().filter(|c| !SUB.1.contains(*c) && *c != '′' && !ACCENTS.iter().any(|(_, m)| m == c));
    !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()) || rest.next().is_some() && rest.next().is_none()
}

/// `s` in the small letters of `map` (what is there, how it is written small); none when one of
/// them has no small form.
fn small(s: &str, map: (&str, &str)) -> Option<String> {
    if s.is_empty() {
        return None;
    }
    s.chars().filter(|c| *c != ' ').map(|c| map.0.chars().position(|x| x == c).and_then(|i| map.1.chars().nth(i))).collect()
}

/// `a+b` in brackets, where what follows or comes before would pull it apart; `ab` and `x²`
/// alone in a fraction would read as something else only with a sign or a space in them.
fn together(s: &str) -> String {
    let s = s.trim();
    let one = s.chars().all(char::is_numeric) || s.chars().filter(|c| c.is_alphanumeric() && !SUPER.1.contains(*c) && !SUB.1.contains(*c)).count() <= 1 && !s.contains(['+', '-', '−', '/', ' ', '·', '∑', '∏', '∫', '∬', '∮', '∇', '¬', '∀', '∃']);
    if one { s.to_string() } else { format!("({s})") }
}

#[cfg(test)]
mod tests {
    use super::unicode;

    #[test]
    fn simple_formulas_are_written_in_unicode() {
        for (tex, want) in [
            ("x^2", "x²"),
            ("x_i^{n+1}", "xᵢⁿ⁺¹"),
            (r"\sqrt{n}", "√n"),
            (r"\sqrt{a+b}", "√(a+b)"),
            (r"\sqrt[3]{8}", "∛8"),
            (r"\alpha \leq \beta", "α ≤ β"),
            (r"\alpha\le\beta", "α ≤ β"),
            (r"\sum_{i=1}^{n} i^2", "∑ᵢ₌₁ⁿ i²"),
            (r"\frac{a}{b}", "a/b"),
            (r"\frac{n(n+1)}{2}", "(n(n+1))/2"),
            (r"\frac{1}{2a}", "1/(2a)"),
            (r"n = \frac{-b \pm \sqrt{b^2 - 4ac}}{2a}", "n = (-b ± √(b² - 4ac))/(2a)"),
            (r"e^{-x}", "e⁻ˣ"),
            (r"f'(x)", "f′(x)"),
            (r"\left( x \right)", "( x )"),
            (r"\mathbb{R}^n", "ℝⁿ"),
            (r"\hat{x}", "x\u{302}"),
            (r"\sin x + \log_2(n)", "sin x + log₂(n)"),
            (r"x \text{ if } y", "x if y"),
            (r"90^\circ", "90°"),
            (r"\Delta v = 3 \cdot v_e", "Δv = 3 · vₑ"),
            (r"\{1, 2\}", "{1, 2}"),
        ] {
            assert_eq!(unicode(tex).as_deref(), Some(want), "{tex}");
        }
    }

    /// On one line a fraction, a root and a script must not take in what stands next to them.
    #[test]
    fn no_formula_reads_as_another_one() {
        for (tex, want) in [
            (r"\frac{1}{2}mv^2", Some("(1/2)mv²")),
            (r"\frac{1}{2} m", Some("(1/2) m")),
            (r"\frac12\,m", Some("(1/2) m")),
            (r"2\frac{1}{2}", Some("2(1/2)")),
            (r"2\,\frac{1}{2}", Some("2 (1/2)")),
            (r"{\frac{1}{2}}x", Some("(1/2)x")),
            (r"{a+\frac{1}{2}}x", Some("a+(1/2)x")),
            (r"\mathrm{\frac{1}{2}}x", Some("(1/2)x")),
            (r"\frac{a}{b}\frac{c}{d}", Some("(a/b)(c/d)")),
            (r"\frac{a}{b}^2", Some("(a/b)²")),
            (r"\frac{a}{b} ^2", Some("(a/b)²")),
            (r"\frac{a}{b}_1", Some("(a/b)₁")),
            (r"\frac{a}{b}'", Some("(a/b)′")),
            (r"\frac{a}{b}(x)", Some("(a/b)(x)")),
            (r"(x)\frac{a}{b}", Some("(x)(a/b)")),
            (r"a/\frac{b}{c}", Some("a/(b/c)")),
            (r"a \div \frac{b}{c}", Some("a ÷ (b/c)")),
            (r"\sin\frac{x}{2}", Some("sin (x/2)")),
            (r"x^2\frac{a}{b}", Some("x²(a/b)")),
            (r"-\frac{a}{b}", Some("-a/b")),
            (r"a-\frac{b}{c}", Some("a-b/c")),
            (r"-\frac{a}{b}c", Some("-(a/b)c")),
            (r"(\frac{a}{b}, \frac{c}{d})", Some("(a/b, c/d)")),
            (r"x = \frac{a}{b} + c", Some("x = a/b + c")),
            (r"\frac{\frac{a}{b}}{c}", Some("(a/b)/c")),
            (r"\frac{a}{\frac{b}{c}}", Some("a/(b/c)")),
            (r"\frac{\sqrt{x}}{2}", Some("(√x)/2")),
            (r"\frac{1}{\sqrt{2}}", Some("1/√2")),
            (r"\frac{\sum x}{2}", Some("(∑x)/2")),
            (r"\frac{-a}{b}", Some("(-a)/b")),
            (r"\sqrt{x}y", Some("(√x)y")),
            (r"\sqrt{x} y", Some("(√x) y")),
            (r"\sqrt{x}^2", Some("(√x)²")),
            (r"\sqrt{x}/y", Some("(√x)/y")),
            (r"\sqrt{x^2}", Some("√(x²)")),
            (r"\sqrt{x_1}", Some("√x₁")),
            (r"\sqrt\frac{a}{b}", Some("√(a/b)")),
            (r"2\sqrt{x}", Some("2√x")),
            (r"2\sqrt[n]{x}", Some("2(ⁿ√x)")),
            (r"\sqrt[n]{x}", Some("ⁿ√x")),
            (r"{ab}^2", Some("(ab)²")),
            (r"{a+b}_1", Some("(a+b)₁")),
            (r"{x^2}^3", Some("(x²)³")),
            (r"{x_1}^2", Some("x₁²")),
            (r"{x}^2", Some("x²")),
            (r"{10}^2", Some("10²")),
            (r"\mathrm{ab}^2", Some("(ab)²")),
            (r"\text{ab}^2", Some("(ab)²")),
            (r"f'^2", Some("f′²")),
            (r"x ^2", Some("x²")),
            (r"\sum\limits_{i=1}^n i", Some("∑ᵢ₌₁ⁿ i")),
            (r"{}^2x", Some("²x")),
            (r"x{}^2", None),
            (r"x^2{}^3", None),
            (r"x^2^3", None),
            (r"x_1_2", None),
            (r"x^2'", None),
            (r"a\,^2", None),
            (r"x^\frac{1}{2}", None),
            (r"x^{\frac{1}{2}}", None),
            (r"\binom{n}{k}", None),
            (r"{n \choose k}", None),
            (r"{a \over b}c", None),
        ] {
            assert_eq!(unicode(tex).as_deref(), want, "{tex}");
        }
    }

    #[test]
    fn what_unicode_cannot_write_has_none() {
        for tex in [
            r"\begin{pmatrix} a & b \end{pmatrix}", r"x^{q}", r"x_{b}", r"x^{2^n/3}", r"\unknown{x}", r"a \\ b", r"\frac{a}", "x^", "{x", "x}", "", " ", r"\", r"\hat{ab}",
            r"\mathbb{X}", r"\text{a", r"\sqrt[q]{x}", r"\includegraphics{http://example.org/x}",
        ] {
            assert_eq!(unicode(tex), None, "{tex}");
        }
    }

    #[test]
    fn small_letters_line_up() {
        for (a, b) in [super::SUPER, super::SUB] {
            assert_eq!(a.chars().count(), b.chars().count());
        }
    }

    #[test]
    fn deep_nesting_ends() {
        assert_eq!(unicode(&"{".repeat(100_000)), None);
        assert_eq!(unicode(&r"\frac".repeat(100_000)), None);
        assert_eq!(unicode(&"x^".repeat(100_000)), None);
        assert_eq!(unicode(&r"\sqrt".repeat(100_000)), None);
    }
}
