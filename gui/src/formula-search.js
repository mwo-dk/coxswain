// marked-katex-extension looks for a document's formulas again from every bit of text, to the end
// of the text: 160 KB of `$\\` lines took 38 s before a formula was drawn (#1529). Here the same
// places are found, each looked at once: what was found is kept, counted from the text's end,
// which stays put while marked takes the text from its front.

/** As the extension's, for a formula in the line and one on lines of its own. */
const INLINE = /^(\${1,2})(?!\$)(?:\\.|[^\\\n])*?(?:\\.|[^\\\n$])\1/;
const BLOCK = /^\${1,2}\n/;

/** The extension's two, finding the same formulas. */
export function quickSearch([inline, block]) {
  // The texts marked is inside of, each shorter than the one it is in (a link's in its line's). Of
  // each: marked's list for it, what is left of it, and in it the next formula (`at`) and the end
  // of the `$`s before that (`cut`).
  const texts = [];
  const dead = {}; // by its `$`s: a text in which a block found no end, so none begun later does

  const run = (src, i) => {
    while (src[i] === "$") i++;
    return i;
  };
  return [
    {
      ...inline,
      tokenizer(src, all) {
        const n = src.length;
        while (texts.length && texts.at(-1).all !== all && texts.at(-1).left <= n) texts.pop();
        if (texts.at(-1)?.all !== all) texts.push({ all });
        texts.at(-1).left = n;
        return inline.tokenizer(src, all);
      },
      // Where the next formula begins, counted from the `$`s before it, as the extension has it.
      start(src) {
        const n = src.length;
        // Asked for the text read last, less a letter. But marked reads a link's text first, and
        // may then give the link up and go on in the line.
        while (texts.length > 1 && texts.at(-1).left !== n + 1) texts.pop();
        const text = texts.at(-1);
        let cut = run(src, 0);
        if (cut && INLINE.test(src)) return 0;
        if (text.at <= n - cut) return text.at ? n - text.at - Math.max(cut, n - text.cut) : undefined;
        const open = {}; // by its `$`s: the end of a line in which no formula ends
        for (let i; (i = src.indexOf("$", cut)) >= 0; ) {
          const end = run(src, i);
          if (end - i < 3 && !(i < open[end - i])) {
            const rest = src.slice(i);
            if (INLINE.test(rest)) {
              text.at = n - i;
              text.cut = n - cut;
              return i - cut;
            }
            const line = rest.search(/[\n\u2028\u2029]/);
            open[end - i] = line < 0 ? n : i + line;
          }
          cut = end;
        }
        text.at = 0;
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
