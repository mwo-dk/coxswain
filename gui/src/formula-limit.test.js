// A document's own commands (`\def`, `\newcommand`) are drawn, but what they bring is bounded: a
// formula of 2 KB that used a long one hundreds of times held the window for minutes (#1529).
// Counted by what KaTeX drew, never by a clock. Each test draws in a page of its own (fresh
// modules), as the count is kept for a page's whole life.
import { test } from "node:test";
import assert from "node:assert/strict";
import { registerHooks } from "node:module";
import { FORMULA_LETTERS, FORMULA_TOKENS, PAGE_LETTERS, PAGE_TOKENS } from "./formula-limit.js";

Object.assign(globalThis, { __MODULE_DIAGRAMS__: false, __MODULE_DOCUMENTS__: false, __MODULE_OFFICE__: false });
registerHooks({
  resolve(name, context, next) {
    if (name.endsWith(".css")) return { url: "data:text/javascript,", shortCircuit: true };
    const found = next(name, context);
    const page = /\?page=\d+$/.exec(context.parentURL ?? "")?.[0];
    return page && found.url.startsWith("file:") ? { ...found, url: found.url + page } : found;
  },
});

let pages = 0;
/** The renderers of a page just opened. The sanitizer needs a browser; here it passes all on. */
async function page() {
  const q = `?page=${++pages}`;
  (await import(import.meta.resolve("dompurify") + q)).default.sanitize = (html) => html;
  return import(import.meta.resolve("./docs-render.js") + q);
}
/** The letters x drawn (each once in the MathML), and the formulas left as their source. */
const xs = (html) => [...html.matchAll(/<(?:mi|mtext)[^>]*>(x+)<\/(?:mi|mtext)>/g)].reduce((n, m) => n + m[1].length, 0);
const sources = (html) => (html.match(/class="katex-error"/g) ?? []).length;
const x = (n) => "x".repeat(n);
const uses = (body, n) => `$\\def\\a{${body}}${"\\a".repeat(n)}$`;

test("a document's own commands are drawn", async () => {
  const { renderMarkdown } = await page();
  for (const tex of [
    "\\def\\R{\\mathbb R}\\R^x",
    "\\newcommand{\\pair}[2]{\\left(#1,#2\\right)}\\pair{x}{\\pair{x}{x}}",
    "\\renewcommand{\\vec}[1]{\\mathbf{#1}}\\vec y x",
    "\\edef\\b{xx}\\edef\\c{\\b\\b}\\c",
    "\\let\\f\\frac\\f{x}{x}",
    "\\def\\row#1;{x#1}\\row 2;",
    "\\def\\outer#1{\\def\\inner##1{#1##1}\\inner x}\\outer x",
    "\\def\\code{\\verb|x|}\\code",
    `\\def\\a{${x(100)}}${"\\a".repeat(50)}`,
  ]) {
    const html = await renderMarkdown(`$${tex}$ and $y^2$`);
    assert.equal(sources(html), 0, tex);
    assert.ok(xs(html) > 0, tex);
  }
});

for (const [what, tex] of [
  ["a long body used often", uses(x(1000), 40)],
  ["commands within commands", `$\\def\\a{${x(40)}}\\def\\b{${"\\a".repeat(30)}}\\def\\c{${"\\b".repeat(30)}}\\c$`],
  ["\\edef, whose body is written out at once", `$\\def\\a{${x(900)}}\\edef\\b{\\a}${"\\b".repeat(40)}$`],
  ["an argument repeated", `$\\newcommand{\\a}[1]{${"#1".repeat(200)}}\\a{${x(200)}}$`],
  ["arguments within arguments", `$\\newcommand{\\a}[1]{${"#1".repeat(40)}}\\a{\\a{${x(30)}}}$`],
  ["a second name for a command", `$\\def\\a{${x(1000)}}\\let\\b\\a${"\\b".repeat(40)}$`],
  ["a command defined in a group", `$\\def\\a{x}{\\def\\a{${x(1000)}}{${"\\a".repeat(40)}}}$`],
  // One token each to KaTeX, however long.
  ["\\verb", uses(`\\verb|${x(1000)}|`, 40)],
  ["\\verb as an argument", `$\\newcommand{\\a}[1]{${"#1".repeat(40)}}\\a{\\verb|${x(1000)}|}$`],
  ["a letter with many accents", uses(`z${"\u0301".repeat(100)}`, 200)],
  ["a command that does not exist, drawn as its name", uses(`\\${x(1000)}`, 40)],
  ["KaTeX's own command that repeats", `$\\def\\a{}\\bra@ket{}{${x(400)}}{}{${"|".repeat(400)}}$`],
])
  test(`${what} is bounded, and its source shown`, async () => {
    const { renderMarkdown } = await page();
    const html = await renderMarkdown(`${tex} then $y^2$`);
    assert.equal(sources(html), 1);
    assert.equal(xs(html), 0);
    assert.ok(html.includes(tex.slice(1, 5)), "its source");
    assert.match(html, /<mi>y<\/mi>/, "the next one is drawn");
    assert.ok(html.length < 3 * tex.length + 5000, String(html.length));
  });

test("many formulas of one page count together, a notebook's cells too", async () => {
  const one = uses(x(FORMULA_TOKENS / 10), 9); // each within its own limit
  const n = Math.ceil((PAGE_TOKENS / FORMULA_TOKENS) * 3);
  const cells = Array.from({ length: n }, () => ({ cell_type: "markdown", source: one }));
  for (const draw of [(r) => r.renderMarkdown(Array(n).fill(one).join("\n\n")), (r) => r.renderNotebook(JSON.stringify({ cells }))]) {
    const html = await draw(await page());
    assert.ok(xs(html) > 0 && xs(html) <= PAGE_TOKENS, String(xs(html)));
    assert.ok(sources(html) >= n / 2, String(sources(html)));
  }
});

test("a paper that repeats its commands in every formula is drawn whole", async () => {
  const { renderMarkdown } = await page();
  const own = String.raw`\newcommand{\RR}{\mathbb{R}}\newcommand{\norm}[1]{\left\lVert #1 \right\rVert}\newcommand{\E}[1]{\mathbb{E}\left[#1\right]}\newcommand{\dd}{\mathrm{d}}\newcommand{\half}{\frac{1}{2}}`;
  const one = String.raw`$${own}\forall x \in \RR^n: \norm{x + y} \le \norm{x} + \norm{y} \implies \E{\norm{x}^2} = \half \int x^2 \dd x \pmod{n} \iff \dots$`;
  const html = await renderMarkdown(Array(400).fill(one).join("\n\n"));
  assert.equal(sources(html), 0);
  assert.ok(xs(html) > 400);
});

test("a formula that defines nothing has no tokens counted", async () => {
  const { renderMarkdown } = await page();
  const spent = await renderMarkdown(Array(30).fill(uses(x(1000), 40)).join("\n\n"));
  assert.equal(sources(spent), 30);
  const html = await renderMarkdown(`$a \\implies b \\pmod{n} \\dots$ and $${"\\KaTeX ".repeat(300)}$`);
  assert.equal(sources(html), 0);
});

test("an argument repeated is counted before it is written out", async () => {
  const { renderMarkdown } = await page();
  // 3,000 times 3,000 letters.
  const html = await renderMarkdown(`$\\newcommand{\\a}[1]{${"#1".repeat(3000)}}\\a{${x(3000)}}$`);
  assert.equal(sources(html), 1);
});

test("formulas are drawn up to a length, each and all of a document together", async () => {
  const { renderMarkdown, renderNotebook } = await page();
  const long = "x+".repeat(FORMULA_LETTERS / 2);
  assert.equal(sources(await renderMarkdown(`$${long}$`)), 0);
  const html = await renderMarkdown(`$${long}x$ then $y^2$`);
  assert.equal(sources(html), 1);
  assert.match(html, /<mi>y<\/mi>/);
  const fit = PAGE_LETTERS / FORMULA_LETTERS;
  const cells = Array(fit + 3).fill({ cell_type: "markdown", source: `$${long}$` });
  assert.equal(sources(await renderNotebook(JSON.stringify({ cells }))), 3);
  // Counted from the start in the next one: the guide shows page after page.
  assert.equal(sources(await renderMarkdown(Array(fit + 3).fill(`$${long}$`).join("\n\n"))), 3);
});

test("an accent counts as ten letters, a letter's own too", async () => {
  const { renderMarkdown } = await page();
  for (const one of [`y${"\u0301".repeat(50)}`, "\\text{\u1ebf}"]) {
    assert.equal(sources(await renderMarkdown(`$${one}$`)), 0);
    assert.equal(sources(await renderMarkdown(`$${one.repeat(FORMULA_LETTERS / 20)}$`)), 1);
  }
  // 501 letters each, so 399 fit.
  assert.equal(sources(await renderMarkdown(Array(1000).fill(`$y${"\u0301".repeat(50)}$`).join("\n\n"))), 601);
});

test("a Mermaid label counts with the document's formulas, and no formula of Ask does", async () => {
  const { countFormula, limitFormulas, newDocument } = await import("./formula-limit.js");
  const { default: katex } = await import(import.meta.resolve("katex") + `?page=${++pages}`);
  limitFormulas(katex, /\\def/);
  // As Mermaid calls it (`renderKatexUnsanitized`), and as Ask does.
  const label = (tex) => katex.renderToString(tex, { throwOnError: true, displayMode: true, output: "mathml" });
  const fit = x(FORMULA_LETTERS);
  newDocument();
  assert.throws(() => label(`${fit}x`), /too long/);
  for (let n = 0; n < PAGE_LETTERS; n += 2 * FORMULA_LETTERS) {
    countFormula(fit);
    assert.equal(xs(label(fit)), FORMULA_LETTERS);
  }
  assert.throws(() => label("x"), /too long/);
  assert.throws(() => countFormula("x"), /too long/);
  assert.equal(xs(katex.renderToString(`${fit}x`, { throwOnError: true })), FORMULA_LETTERS + 1);
});

test("Mermaid still calls KaTeX as that test does", async () => {
  const { readdirSync, readFileSync } = await import("node:fs");
  const dir = new URL("./chunks/mermaid.core/", import.meta.resolve("mermaid"));
  const calls = readdirSync(dir).filter((f) => f.endsWith(".mjs")).flatMap((f) => readFileSync(new URL(f, dir), "utf8").match(/katex\.render\w*\(\w+, \{[^}]*\}/g) ?? []);
  assert.ok(calls.length);
  for (const call of calls) assert.match(call, /renderToString\([^]*\boutput:/);
});

test("a formula nested too deep for the browser shows its source, not an error for the page", async () => {
  const { renderMarkdown } = await page();
  const html = await renderMarkdown(`# Title\n\n$${"\\sqrt{".repeat(1400)}x<b>${"}".repeat(1400)}$ then $y^2$`);
  assert.equal(sources(html), 1);
  assert.ok(html.includes("x&lt;b&gt;") && !html.includes("<b>"));
  assert.match(html, /<mi>y<\/mi>/);
});
