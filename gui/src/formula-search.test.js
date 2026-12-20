// The formulas of a document are found where marked-katex-extension finds them, each place looked
// at once: 160 KB of `$\\` lines took the extension 38 s (#1529). Counted by the searches made.
import { test } from "node:test";
import assert from "node:assert/strict";
import { Marked } from "marked";
import katexExtension from "marked-katex-extension";
import { quickSearch } from "./formula-search.js";

const { extensions } = katexExtension({ nonStandard: true });
const reader = (list) => new Marked({ extensions: list.map((e) => ({ ...e, renderer: (t) => `<${e.name} ${t.displayMode}>${t.text}</${e.name}>` })) });
const theirs = reader(extensions);
const ours = reader(quickSearch(extensions));

test("the same texts are formulas as before", () => {
  // A link that holds another is given up, and its text read again as part of the line; a line
  // also ends at U+2028 and U+2029 for a backslash.
  for (const text of ["[see $b$ in [the paper](u)](v)", "[a [b](u) c](v) $x$ d", "a $\\\u2028$b$", "a $\\\u2029$b$"]) {
    assert.match(theirs.parse(text), /<inlineKatex/);
    assert.equal(ours.parse(text), theirs.parse(text), JSON.stringify(text));
  }
  const bits = ["$", "$", "$$", "\\", "\\\\", "a", "b ", "  \n", "\n", "\n\n", "*", "**", "_", "`", "[x](y)", "<b>", "www.a.com ", "a@b.co ", "5", "# ", "|", "~~", "- ", "$\n", "\n$\n", "\n> ", "$$\n", "\n|-|-|\n", "\n$$\n", "[", "](u)", "![", "\\\u2028", "\u2029"];
  let seed = 1;
  const pick = (n) => Math.floor((seed = (seed * 48271) % 2147483647) / 2147483647 * n);
  let formulas = 0;
  for (let i = 0; i < 30000; i++) {
    const text = Array.from({ length: 2 + pick(40) }, () => bits[pick(bits.length)]).join("");
    const html = theirs.parse(text);
    assert.equal(ours.parse(text), html, JSON.stringify(text));
    formulas += /<(inline|block)Katex/.test(html);
  }
  assert.ok(formulas > 10000, String(formulas));
});

test("a text full of dollar signs is searched once", () => {
  const { exec } = RegExp.prototype;
  for (const [unit, most] of [["$\\\\\n", 3], ["$_\n", 3], ["$  \n", 3], ["a\\$", 1], ["$\\\\ *x$\\\\*\n", 6], ["[a$\\ [b](u)](v) ", 6], ["$\n# \\\n", 4]]) {
    let searches = 0;
    RegExp.prototype.exec = function (text) {
      // Those that look for a formula's end, for the whole of a line or of the document.
      if (text.startsWith("$") && this.source.startsWith("^(\\${1,2})")) searches++;
      return exec.call(this, text);
    };
    try {
      ours.parse(unit.repeat(500));
    } finally {
      RegExp.prototype.exec = exec;
    }
    assert.ok(searches > 0 && searches <= most * 500, `${JSON.stringify(unit)}: ${searches}`);
  }
});

test("a block that never ends is looked for once", () => {
  const [inline, block] = extensions;
  let searches = 0;
  const counted = { ...block, tokenizer: (...how) => (searches++, block.tokenizer(...how)) };
  reader(quickSearch([inline, counted])).parse("$\n# \\\n".repeat(500));
  assert.ok(searches <= 2, String(searches));
});
