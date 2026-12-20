// marked-katex-extension looks for a document's formulas again from every bit of text, to the end
// of the text: 160 KB of `$\\` lines took 38 s before a formula was drawn (#1529). Here the same
// places are found, each looked at once: what was found is kept, counted from the text's end,
// which stays put while marked takes the text from its front.

/** As the extension's, for a formula in the line and one on lines of its own. */
const INLINE = /^(\${1,2})(?!\$)(?:\\.|[^\\\n])*?(?:\\.|[^\\\n$])\1/;
const BLOCK = /^\${1,2}\n/;

/** The extension's two, finding the same formulas. */
export function quickSearch([inline, block]) {
  let tokens; // marked's list for the text it reads now
  const next = new WeakMap(); // by it: the next formula and the end of the `$`s before it
  const dead = {}; // by its `$`s: a text in which a block found no end, so none begun later does

  const run = (src, i) => {
    while (src[i] === "$") i++;
    return i;
  };
  return [
    {
      ...inline,
      tokenizer(src, all) {
        tokens = all;
        return inline.tokenizer(src, all);
      },
      // Where the next formula begins, counted from the `$`s before it, as the extension has it.
      start(src) {
        const n = src.length;
        let cut = run(src, 0);
        if (cut && INLINE.test(src)) return 0;
        const known = next.get(tokens);
        if (known && known.at <= n - cut) return known.at ? n - known.at - Math.max(cut, n - known.cut) : undefined;
        const open = {}; // by its `$`s: the end of a line in which no formula ends
        for (let i; (i = src.indexOf("$", cut)) >= 0; ) {
          const end = run(src, i);
          if (end - i < 3 && !(i < open[end - i])) {
            if (INLINE.test(src.slice(i))) {
              next.set(tokens, { at: n - i, cut: n - cut });
              return i - cut;
            }
            const line = src.indexOf("\n", i);
            open[end - i] = line < 0 ? n : line;
          }
          cut = end;
        }
        next.set(tokens, { at: 0 });
      },
    },
    {
      ...block,
      tokenizer(src, all) {
        const mark = BLOCK.exec(src)?.[0];
        if (!mark || dead[mark]?.slice(-src.length) === src) return;
        const found = block.tokenizer(src, all);
        if (!found) dead[mark] = src;
        return found;
      },
    },
  ];
}
