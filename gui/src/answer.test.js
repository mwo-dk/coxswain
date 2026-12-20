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
const { FORMULA, FORMULA_OPTIONS } = await import("data:text/javascript," + encodeURIComponent(`${decl("FORMULA")}${decl("FORMULA_OPTIONS")}export { FORMULA, FORMULA_OPTIONS };`));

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
