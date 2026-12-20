// An answer of Ask is untrusted: a model wrote it after reading the user's files. What it wrote
// becomes text (Answer.svelte); only its formulas become HTML, KaTeX's own. Whatever a formula
// asks for, nothing in that HTML loads or leads anywhere.
import { test } from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import katex from "katex";

const read = (p) => readFileSync(new URL(p, import.meta.url), "utf8").replaceAll("\r\n", "\n");
const src = read("./docs-render.js");
const decl = (name) => src.slice(src.indexOf(`const ${name} =`), src.indexOf("};\n", src.indexOf(`const ${name} =`)) + 3);
const line = (name) => src.match(new RegExp(`^const ${name} = .*;$`, "m"))[0] + "\n";
const { FORMULA, FORMULA_OPTIONS, DEFINES } = await import("data:text/javascript," + encodeURIComponent(`${decl("FORMULA")}${line("FORMULA_OPTIONS")}${line("DEFINES")}export { FORMULA, FORMULA_OPTIONS, DEFINES };`));

/** The tags and attributes of KaTeX's HTML, its text left out. */
const tags = (html) => (html.match(/<[^>]*>/g) ?? []).join("\n");
const draw = (tex) => {
  try {
    return katex.renderToString(tex, { ...FORMULA_OPTIONS, displayMode: true });
  } catch {
    return "";
  }
};

test("no formula loads or leads anywhere", () => {
  const u = "https://evil.example/x.png";
  for (const tex of [
    `\\includegraphics[height=1em]{${u}}`, `\\href{${u}}{x}`, `\\url{${u}}`, `\\htmlStyle{background:url(${u})}{x}`, `\\htmlData{a=${u}}{x}`, `\\htmlClass{a}{x}`, `\\htmlId{a}{x}`,
    `\\color{url(${u})}x`, `\\textcolor{red;background:url(${u})}{x}`, `\\colorbox{url(${u})}{x}`, `\\fcolorbox{red}{url(${u})}{x}`, `\\text{<img src="${u}">}`, `\\text{"><svg><image href="${u}"/></svg>}`,
    `\\sqrt{x^2}`, `\\def\\a{\\includegraphics{${u}}}\\a`, `\\rule{1em}{1em}`, `\\unicode{x}`, `x_{<style>@import '${u}'</style>}`,
  ]) {
    const t = tags(draw(tex));
    assert.doesNotMatch(t, /<(img|image|a|use|style|script|iframe|object|video|audio|source|picture|link)\b/i, tex);
    assert.doesNotMatch(t, /\b(src|srcset|href|poster|on\w+)\s*=|url\(|evil/i, tex);
  }
  assert.match(draw("\\sqrt{x^2}"), /<svg/, "the test draws");
});

test("no formula grows without end or over the window", () => {
  assert.equal(draw("\\def\\a{\\a\\a}\\a"), "");
  const sizes = [...draw("\\rule{9999em}{9999em}").matchAll(/(?:width|height):\s*([\d.]+)em/g)].map((m) => +m[1]);
  assert.ok(sizes.length && Math.max(...sizes) <= 25, String(sizes));
});

test("a formula that defines a command is not drawn, whatever KaTeX has for it", () => {
  assert.match(src, /if \(DEFINES\.test\(tex\)\) throw/, "asked before KaTeX is");
  const all = new Set([...readFileSync(new URL(import.meta.resolve("katex")), "utf8").matchAll(/"\\\\([a-zA-Z@]+)\*?"/g)].map((m) => "\\" + m[1]));
  assert.ok(all.size > 900, String(all.size));
  const works = (tex) => {
    try {
      katex.renderToString(tex, { ...FORMULA_OPTIONS });
      return true;
    } catch {
      return false;
    }
  };
  // `\zz` is no command: a formula that ends in one is drawn only when `n` defined it.
  const define = (n) => ["\\zz yy\\zz", "\\zz{yy}\\zz", "{\\zz}{yy}\\zz", "\\zz=y\\zz", "\\zz{y}{y}\\zz"].some((rest) => works(n + rest));
  const { log, error } = console;
  Object.assign(console, { log() {}, error() {} }); // `\show` and `\message` write there
  // `\\verb` writes what follows it as it stands.
  const found = [...all].filter((n) => n !== "\\verb" && define(n));
  Object.assign(console, { log, error });
  for (const n of ["\\def", "\\gdef", "\\edef", "\\xdef", "\\let", "\\futurelet", "\\newcommand", "\\providecommand"]) assert.ok(found.includes(n), n);
  for (const n of [...found, "\\renewcommand", "\\global", "\\long"]) assert.match(`x${n}\\zz`, DEFINES, n);
  // KaTeX's inner commands keep text for later, or repeat it.
  for (const tex of ["\\tag{x}\\df@tag\\df@tag", "\\bra@ket{}{xx}{}{}{|||}"]) assert.match(tex, DEFINES, tex);
  // What only looks like one is drawn, and 25 arrows are no runaway macro.
  for (const tex of ["\\left(x\\right)", "\\leq", "\\longrightarrow", "\\deg", "\\pmod{n}", "\\Braket{a|b}", "a \\implies ".repeat(25)]) assert.ok(!DEFINES.test(tex) && works(tex), tex);
});

test("the sanitizer drops what loads, should KaTeX ever make it", () => {
  for (const t of ["img", "image", "a", "use", "style", "source", "picture"]) assert.ok(FORMULA.FORBID_TAGS.includes(t), t);
  for (const a of ["src", "srcset", "href", "xlink:href"]) assert.ok(FORMULA.FORBID_ATTR.includes(a), a);
});

test("an answer's words become text, only a formula HTML, and the Markdown preview's reader is left alone", () => {
  const page = read("./Answer.svelte");
  assert.deepEqual(page.match(/\{@html [^}]*\}/g), ["{@html html}"]);
  assert.match(page, /\{@const html = draw\?\.\(s\.text, display\)\}/);
  assert.doesNotMatch(page, /<(img|image|iframe|a)\b|renderMarkdown|marked\(/i);
});
