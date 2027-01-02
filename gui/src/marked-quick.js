// marked's own rules, asked so that a long text costs what its length does (#1540). A log pasted
// into a Markdown file is one paragraph of thousands of lines, and there marked
// - reads the whole paragraph in one regular expression, a line at each turn of a loop. WebKit's
//   engine keeps a way back for every turn and gives up on a long one, as if there were no
//   paragraph; marked then takes one line and asks again, for every line: 80 KB held the window
//   for minutes;
// - asks of every line of a list's item if the rest is a heading underlined with `===`;
// - looks from every `_` that may open *emphasis* through the rest of the text for its end.
// Each answer here is the one marked would give, so the HTML stays the same.
import { Lexer } from "marked";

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
/** A rule as marked has it, whatever `exec` it was given here. */
const ask = (rule, text) => RegExp.prototype.exec.call(rule, text);
/** The rules that read a paragraph, a line at a time. None of them ever goes back over a line. */
function readByLine({ paragraph, blockquote, lheading }) {
  // All three are cut before one is replaced: marked's own stay together.
  const [line, next] = parts(paragraph, /^\^\((\[\^\\n\]\+)\(\?:([^]+)\)\*\)$/);
  // marked 18.4 reads the first line of a quote with one more refusal (` {4}`) than the lines after it.
  const [mark, firstFilled, firstLazy, filled, lazy] = parts(blockquote, /^\^\(( \{0,3\}> \?)\(\?:(\(\?!\[ \\t\]\*\(\?:\\n\|\$\)\| \{4\}\))\(\(\[\^\\n\]\+\(\?:([^]+)\)\*\)\)\|\[\^\\n\]\*\)\(\?:\\n\|\$\)\)\(\?: \{0,3\}> \?\(\?:(\(\?!\[ \\t\]\*\(\?:\\n\|\$\)\))\(\(\[\^\\n\]\+\(\?:([^]+)\)\*\)\)\|\[\^\\n\]\*\)\(\?:\\n\|\$\)\)\*$/);
  const [begin, newline, underline] = parts(lheading, /^\^([^]+)\(\(\?:\[\^\\n\]\|([^]+)\)\+\?\)([^]+)$/);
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

  let none = ""; // a text that had no such heading as far as `read`: nor has one begun at a later line of that
  let read = 0;
  lheading.exec = (src) => {
    const skipped = none.length - src.length;
    if (skipped > 0 && skipped <= read && none[skipped - 1] === "\n" && none.endsWith(src)) return null;
    if (after(begin, src, 0) < 0) return null;
    for (let i = 0; ; ) {
      i = after(rest, src, i);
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
  for (let r; (r = ask(rule, text)); ) {
    const run = r.slice(1).find(Boolean);
    if (!run) continue;
    const opens = r[3] || r[4];
    at.push(r.index + r[0].length - run.length);
    open.push(open.at(-1) + (opens ? run.length : -run.length));
    closes.push(!opens);
  }
  const least = new Array(at.length + 1).fill(Infinity);
  for (let i = at.length; i--; ) least[i] = closes[i] ? Math.min(least[i + 1], open[i + 1]) : least[i + 1];
  return { at, open, least };
}

/** Emphasis that nothing closes is known from one reading of the text. Asked where marked asks its
 *  rules, not by an `emStrong` of our own: marked reads a text in another way, and some `*` beside
 *  `_` differently, when that is not its own. */
function endlessEmphasis({ emStrongLDelim, emStrongRDelimAst, emStrongRDelimUnd }) {
  // As `runs` reads them: the third and fourth group are for a run that opens.
  for (const [{ source, flags }, groups] of [[emStrongRDelimAst, 6], [emStrongRDelimUnd, 5]])
    if (new RegExp(`${source}|`, flags).exec("").length - 1 !== groups) throw new Error(`marked changed its rule ${source.slice(0, 80)}`);
  // What is known of the text being read: its own texts (a link's, another emphasis's) are read in between.
  let known = {};
  const { inlineTokens } = Lexer.prototype;
  Lexer.prototype.inlineTokens = function (...how) {
    const outer = known;
    known = {};
    try {
      return inlineTokens.apply(this, how);
    } finally {
      known = outer;
    }
  };
  let marks = 0; // of the run that may open emphasis
  emStrongLDelim.exec = (src) => {
    const found = ask(emStrongLDelim, src);
    if (found) marks = [...found[0]].length - 1;
    return found;
  };
  for (const [rule, mark] of [[emStrongRDelimAst, "*"], [emStrongRDelimUnd, "_"]]) {
    /** `text`: what follows the run, so each is the end of the one before. */
    const endless = (text) => {
      if (!(known[mark]?.length >= text.length)) known[mark] = { ...runs(text, rule), length: text.length };
      const all = known[mark];
      const from = all.length - text.length;
      let low = 0;
      for (let high = all.at.length; low < high; ) {
        const mid = (low + high) >> 1;
        if (all.at[mid] < from) low = mid + 1;
        else high = mid;
      }
      // marked passes over one mark in a pair of the other kind (`**_**`).
      const next = text.search(/[_*]/);
      const passed = text[next] === mark ? 0 : 1;
      return marks + all.least[low] - all.open[low] > passed;
    };
    rule.exec = (text) => {
      if (rule.lastIndex || !endless(text)) return ask(rule, text);
      return null;
    };
  }
}

// A marked that has changed its rules keeps them: a long paragraph is slow then, but the window,
// which loads this with the manual, still opens. The tests fail, so it is seen.
for (const quicken of [() => readByLine(Lexer.rules.block.gfm), () => endlessEmphasis(Lexer.rules.inline.gfm)]) {
  try {
    quicken();
  } catch (e) {
    console.error("Markdown: a long paragraph will be slow.", e);
  }
}
