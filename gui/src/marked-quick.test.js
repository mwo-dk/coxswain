// A long paragraph costs what its length does, and every text gives marked's own HTML (#1540).
import assert from "node:assert/strict";
import { registerHooks } from "node:module";
import { test } from "node:test";
import { Lexer, marked } from "marked";

/** What the module says on the console while it loads. */
async function loaded(name) {
  const { error } = console;
  const said = [];
  console.error = (...what) => said.push(what.join(" "));
  try {
    await import(name);
  } finally {
    console.error = error;
  }
  return said;
}
const said = await loaded("./marked-quick.js");

/** marked as it comes: a copy of its own, which nothing here has touched. */
const { marked: plain } = await import(import.meta.resolve("marked") + "?plain");
const html = (by, text) => {
  try {
    return by.parse(text);
  } catch (e) {
    return `throws ${e.message}`; // as marked does for a list in some quotes
  }
};

/** How often marked asks a regular expression, and lexes a piece of text, for `text`. */
function work(text) {
  const { exec, test } = RegExp.prototype;
  const { blockTokens } = Lexer.prototype;
  let n = 0;
  RegExp.prototype.exec = function (s) {
    n++;
    return exec.call(this, s);
  };
  RegExp.prototype.test = function (s) {
    n++;
    return Object.hasOwn(this, "exec") ? !!this.exec(s) : test.call(this, s);
  };
  let pieces = 0;
  Lexer.prototype.blockTokens = function (...how) {
    pieces++;
    return blockTokens.apply(this, how);
  };
  try {
    marked.parse(text);
  } finally {
    Object.assign(RegExp.prototype, { exec, test });
    Lexer.prototype.blockTokens = blockTokens;
  }
  return { n, pieces };
}

test("marked's rules have the shape this was written for", () => {
  // When this fails marked has changed: the app works, but a long paragraph freezes it again.
  assert.deepEqual(said, []);
});

test("a rule marked has changed is left as marked has it", async () => {
  // A marked of its own for each `?changed`, and the module with that one.
  registerHooks({
    resolve(name, context, next) {
      const found = next(name, context);
      const own = /\?changed=\w+$/.exec(context.parentURL ?? "")?.[0];
      return own && name === "marked" ? { ...found, url: found.url + own } : found;
    },
  });
  for (const name of ["paragraph", "blockquote", "lheading", "emStrongRDelimAst", "emStrongRDelimUnd"]) {
    const other = await import(import.meta.resolve("marked") + `?changed=${name}`);
    const { block, inline } = other.Lexer.rules;
    const rules = name in block.gfm ? block.gfm : inline.gfm;
    rules[name] = new RegExp(`(?:${rules[name].source})`, rules[name].flags + "d");
    if (rules === inline.gfm) rules[name] = /(_+)|(\*+)/gu;
    const said = await loaded(`./marked-quick.js?changed=${name}`);
    assert.equal(said.length, 1, name);
    assert.match(said[0], /marked changed/);
    for (const rule of [block.gfm.paragraph, block.gfm.blockquote, block.gfm.lheading])
      assert.equal(Object.hasOwn(rule, "exec"), rules === inline.gfm, name);
    assert.equal(other.marked.parse("> a\nb\n\nc\n===\n"), plain.parse("> a\nb\n\nc\n===\n"));
  }
});

const LINE = "2026-12-01 10:00:07 host app[12]: GET /index.html 200 <took 9ms>\n";

test("a paragraph, a quote and a heading are read a line at a time", () => {
  // WebKit's engine gives up on one read whole; V8's does not, so the lines asked about are counted.
  for (const rule of ["paragraph", "blockquote", "lheading"]) {
    const text = (rule === "blockquote" ? "> " : "") + LINE.repeat(1000);
    const { test } = RegExp.prototype;
    let n = 0;
    RegExp.prototype.test = function (s) {
      n++;
      return test.call(this, s);
    };
    let found;
    try {
      found = Lexer.rules.block.gfm[rule].exec(text);
    } finally {
      RegExp.prototype.test = test;
    }
    assert.equal(!!found, rule !== "lheading");
    assert.ok(n >= 1000 && n < 4000, `${rule}: ${n}`);
  }
});

test("a text eight times as long is eight times the work", () => {
  for (const [line, first = ""] of [
    [LINE],
    [`  ${LINE}`, "- a\n"],
    ['{"_id": "x_1", "a_b": 2}\n'],
    ['File "a_b.py", line 2, in __init__\nFile "x.py", line 3, in _get_x\n'],
    ["*a b* *c\n"],
    ["b\n> a\n", "> a\n"],
  ]) {
    const [few, many] = [100, 800].map((k) => work(first + line.repeat(k)).n);
    assert.ok(many < 9 * few, `${JSON.stringify(line)}: ${few}, then ${many}`);
  }
});

test("a quote's lazy lines are read with the quote", () => {
  for (const lazy of ["b", "é", "(b", '"b"', "  b", "𝐛"]) {
    assert.ok(work("> a\n" + `${lazy}\n> a\n`.repeat(1000)).pieces < 10, lazy);
    assert.ok(work(`> ${lazy}\nb\n`.repeat(1000)).pieces < 10, `> ${lazy}`);
  }
});

test("the HTML is marked's own", () => {
  const same = (text) => assert.equal(html(marked, text), html(plain, text), JSON.stringify(text));
  same(LINE.repeat(50) + "===\n");
  same("> a\nb\n> c\nd\n===\n> e\nf\n- g\n");
  same(">  a\u2028b\n> > c\nd\n");
  const marks = ["_", "_", "__", "*", "**", "***", "~", "a", "b ", "\u00e9", "(", ".", "\\_", " ", "\n", "`", "[x](y)", "[", "](u)", "_a", "a_", "*a", "a*"];
  const lines = ["> ", "> ", ">", ">> ", "a\n", "a\n", "b c\n", "\n", "1a\n", "2. x\n", "- x\n", "  ", "    ", "===\n", "---\n", "> b\n", "> a\n", "```\n", "> ```\n", "|-|-|\n", "|a|b|\n", "# h\n", "<div>\n", "\t", "[x]: u\n", "a  \n", "\u2028", "x_y _z\n", "é\n", "(b\n", "  b\n", "> (b\n", '"', "𝐛", "\ud835", "\udc1b"];
  // The same texts on every run and machine (mulberry32).
  let seed = 1540;
  const random = (n) => {
    seed = (seed + 0x6d2b79f5) | 0;
    let t = Math.imul(seed ^ (seed >>> 15), 1 | seed);
    t = (t + Math.imul(t ^ (t >>> 7), 61 | t)) ^ t;
    return ((t ^ (t >>> 14)) >>> 0) % n;
  };
  for (let i = 0; i < 30_000; i++) {
    const bits = [marks, lines, [...marks, ...lines]][i % 3];
    let text = "";
    for (let k = 2 + random(30); k--; ) text += bits[random(bits.length)];
    same(text);
  }
});
