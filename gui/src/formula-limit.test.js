// A document's own commands (`\def`, `\newcommand`) are drawn, but what they bring is bounded: a
// formula of 2 KB that used a long one hundreds of times held the window for minutes (#1529).
// Counted by what KaTeX drew, never by a clock. Each test draws in a page of its own (fresh
// modules), as the count is kept for a page's whole life.
import { test } from "node:test";
import assert from "node:assert/strict";
import { registerHooks } from "node:module";
import { FORMULA_TOKENS, PAGE_TOKENS } from "./formula-limit.js";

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
const xs = (html) => [...html.matchAll(/<mi[^>]*>(x+)<\/mi>/g)].reduce((n, m) => n + m[1].length, 0);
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
])
  test(`${what} is bounded, and its source shown`, async () => {
    const { renderMarkdown } = await page();
    const html = await renderMarkdown(`${tex} then $y^2$`);
    assert.equal(sources(html), 1);
    assert.equal(xs(html), 0);
    assert.ok(html.includes(tex.slice(1, 9)), "its source");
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

test("a formula that defines nothing is never counted", async () => {
  const { renderMarkdown } = await page();
  const spent = await renderMarkdown(Array(30).fill(uses(x(1000), 40)).join("\n\n"));
  assert.equal(sources(spent), 30);
  const html = await renderMarkdown(`$a \\implies b \\pmod{n} \\dots$ and $${"\\KaTeX ".repeat(300)}$`);
  assert.equal(sources(html), 0);
});

test("an argument repeated is counted before it is written out", async () => {
  const { renderMarkdown } = await page();
  // 30,000 times 30,000 tokens: no memory holds them.
  const html = await renderMarkdown(`$\\newcommand{\\a}[1]{${"#1".repeat(30000)}}\\a{${x(30000)}}$`);
  assert.equal(sources(html), 1);
});

test("a formula nested too deep for the browser shows its source, not an error for the page", async () => {
  const { renderMarkdown } = await page();
  const html = await renderMarkdown(`# Title\n\n$${"\\sqrt{".repeat(20000)}x<b>${"}".repeat(20000)}$ then $y^2$`);
  assert.equal(sources(html), 1);
  assert.ok(html.includes("x&lt;b&gt;") && !html.includes("<b>"));
  assert.match(html, /<mi>y<\/mi>/);
});
