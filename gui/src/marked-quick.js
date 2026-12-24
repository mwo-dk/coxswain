// marked's own rules, asked so that a long text costs what its length does (#1540). A log pasted
// into a Markdown file is one paragraph of thousands of lines, and there marked
// - reads the whole paragraph in one regular expression, a line at each turn of a loop. WebKit's
//   engine keeps a way back for every turn and gives up on a long one, as if there were no
//   paragraph; marked then takes one line and asks again, for every line: 80 KB held the window
//   for minutes;
// - asks of every line of a list's item if the rest is a heading underlined with `===`;
// - looks from every `_` that may open *emphasis* through the rest of the text for its end;
// - reads a quote's lazy lines (`> a`, then `b` without its `>`) as a text each, and joins them.
// Each answer here is the one marked would give, so the HTML stays the same.
import { Lexer, Tokenizer } from "marked";

/** A rule's parts, cut from marked's own, so they stay marked's when it changes them. */
const parts = (rule, shape) => {
  const found = shape.exec(rule.source);
  if (!found) throw new Error(`marked changed its rule ${rule.source.slice(0, 80)}`);
  return found.slice(1).map((source) => new RegExp(source, "y"));
};
/** Where `part` ends when it fits `src` at `i`, else -1. */
const after = (part, src, i) => {
  part.lastIndex = i;
  return part.test(src) ? part.lastIndex : -1;
};
/** The rules that read a paragraph, a line at a time. None of them ever goes back over a line. */
function readByLine({ paragraph, blockquote, lheading }) {
  // All three are cut before one is replaced: marked's own stay together.
  const [line, next] = parts(paragraph, /^\^\((\[\^\\n\]\+)\(\?:([^]+)\)\*\)$/);
  // marked 18.4 reads the first line of a quote with one more refusal (` {4}`) than the lines after it.
  const [mark, firstFilled, firstLazy, filled, lazy] = parts(blockquote, /^\^\(( \{0,3\}> \?)\(\?:(\(\?!\[ \\t\]\*\(\?:\\n\|\$\)\| \{4\}\))\(\(\[\^\\n\]\+\(\?:([^]+)\)\*\)\)\|\[\^\\n\]\*\)\(\?:\\n\|\$\)\)\(\?: \{0,3\}> \?\(\?:(\(\?!\[ \\t\]\*\(\?:\\n\|\$\)\))\(\(\[\^\\n\]\+\(\?:([^]+)\)\*\)\)\|\[\^\\n\]\*\)\(\?:\\n\|\$\)\)\*$/);
  const [begin, newline, underline] = parts(lheading, /^\^([^]+)\(\(\?:\.\|([^]+)\)\+\?\)([^]+)$/);
  const through = (next, src, end) => {
    for (let to; (to = after(next, src, end)) > 0; ) end = to;
    return end;
  };
  paragraph.exec = (src) => {
    const first = after(line, src, 0);
    if (first < 0) return null;
    const text = src.slice(0, through(next, src, first));
    return [text, text];
  };

  const rest = /[^\n]*/y;
  blockquote.exec = (src) => {
    let end = 0;
    for (let i; (i = after(mark, src, end)) > 0; ) {
      const [start, tail] = end ? [filled, lazy] : [firstFilled, firstLazy];
      end = after(rest, src, i);
      if (after(start, src, i) >= 0) end = through(tail, src, end);
      if (src[end] === "\n") end++;
    }
    return end ? [src.slice(0, end)] : null;
  };

  const letters = /.*/y;
  let none = ""; // a text that had no such heading as far as `read`: nor has one begun at a later line of that
  let read = 0;
  lheading.exec = (src) => {
    const skipped = none.length - src.length;
    if (skipped > 0 && skipped <= read && none[skipped - 1] === "\n" && none.endsWith(src)) return null;
    if (after(begin, src, 0) < 0) return null;
    for (let i = 0; ; ) {
      i = after(letters, src, i);
      const end = i > 0 ? after(underline, src, i) : -1;
      if (end > 0) return [src.slice(0, end), src.slice(0, i), src.slice(i).trimStart()];
      const to = after(newline, src, i);
      if (to < 0) {
        none = src;
        read = i;
        return null;
      }
      i = to;
    }
  };
}

/** The runs of `_` or `*` of a text that may open or close emphasis, as marked's rule finds them:
 *  where each begins, how many more were opened than closed after it, and the least of those at a
 *  closing one from there on. */
function runs(text, rule) {
  const at = [];
  const open = [0];
  const closes = [];
  rule.lastIndex = 0;
  for (let r; (r = rule.exec(text)); ) {
    const run = r.slice(1).find(Boolean);
    if (!run) continue;
    const opens = r[3] || r[4];
    at.push(r.index + r[0].length - run.length);
    open.push(open.at(-1) + (opens ? run.length : -run.length));
    closes.push(!opens);
  }
  const least = [Infinity];
  for (let i = at.length; i--; ) least.unshift(0);
  for (let i = at.length; i--; ) least[i] = closes[i] ? Math.min(least[i + 1], open[i + 1]) : least[i + 1];
  return { at, open, least };
}

/** Emphasis that nothing closes is known from one reading of the text. */
function endlessEmphasis({ emStrongRDelimAst, emStrongRDelimUnd }) {
  // As `runs` reads them: the third and fourth group are for a run that opens.
  for (const [{ source, flags }, groups] of [[emStrongRDelimAst, 6], [emStrongRDelimUnd, 5]])
    if (new RegExp(`${source}|`, flags).exec("").length - 1 !== groups) throw new Error(`marked changed its rule ${source.slice(0, 80)}`);
  const { emStrong } = Tokenizer.prototype;
  const known = { _: new Map(), "*": new Map() };
  Tokenizer.prototype.emStrong = function (src, text, before) {
    const mark = src[0];
    if (mark !== "_" && mark !== "*") return;
    // A text's own texts (a link's, another emphasis's) are asked about in between.
    const of = known[mark];
    if (of.size > 100) of.clear();
    const rule = this.rules.inline[mark === "*" ? "emStrongRDelimAst" : "emStrongRDelimUnd"];
    let all = of.get(text);
    if (!all) of.set(text, (all = runs(text, rule)));
    let i = text.length - src.length;
    const from = i;
    while (text[i] === mark) i++;
    let low = 0;
    for (let high = all.at.length; low < high; ) {
      const mid = (low + high) >> 1;
      if (all.at[mid] < i) low = mid + 1;
      else high = mid;
    }
    // marked passes over one mark in a pair of the other kind (`**_**`).
    let next = i;
    while (next < text.length && text[next] !== "_" && text[next] !== "*") next++;
    const passed = text[next] === mark ? 0 : 1;
    if (i - from + all.least[low] - all.open[low] > passed) return;
    return emStrong.call(this, src, text, before);
  };
}

/** A line that is text and nothing else, wherever it comes: it begins with a letter, a number that
 *  is no list's, or a mark that begins nothing. In a quote with its `>`, or lazy, without. */
const QUOTED = / {0,3}> {0,4}(?:[\p{L}({"'.,]|\d+(?![\d.)])).*\n/uy;
const LAZY = / {0,3}(?:[\p{L}({"'.,]|\d+(?![\d.)])).*\n/uy;

/** A quote that begins with a paragraph of such lines is read with the `>` its lazy lines lack. The
 *  last lazy ones stay as they are, with what follows, for marked to judge. */
function lazyQuotes() {
  const { blockquote } = Tokenizer.prototype;
  Tokenizer.prototype.blockquote = function (src) {
    const lines = [];
    let added = 0;
    let keep = 0; // the lines before the last lazy ones, and the `>`s added to them
    let kept = 0;
    for (let i = 0, was = true, to; ; i = to) {
      const quoted = (to = after(QUOTED, src, i)) > 0;
      if (!quoted && (!i || (to = after(LAZY, src, i)) < 0)) break;
      if (!quoted && was) [keep, kept] = [i, added];
      if (!quoted) added++;
      lines.push(quoted ? src.slice(i, to) : `> ${src.slice(i, to)}`);
      was = quoted;
    }
    if (!kept) return blockquote.call(this, src);
    const full = lines.join("").slice(0, keep + 2 * kept);
    const token = blockquote.call(this, full + src.slice(keep));
    token.raw = src.slice(0, token.raw.length - 2 * kept);
    return token;
  };
}

// A marked that has changed its rules keeps them: a long paragraph is slow then, but the window,
// which loads this with the manual, still opens. The tests fail, so it is seen.
for (const quicken of [() => readByLine(Lexer.rules.block.gfm), () => endlessEmphasis(Lexer.rules.inline.gfm), lazyQuotes]) {
  try {
    quicken();
  } catch (e) {
    console.error("Markdown: a long paragraph will be slow.", e);
  }
}
