// How much a document's own commands may bring (#1529). KaTeX's `maxExpand` counts the uses of a
// command, not what each brings: `\def\a{xxx…}\a\a…` of 2 KB held the window for minutes. Here
// every token a use brings is counted, its body and its arguments, in KaTeX's own expander.
// Counted, not timed, so a document looks the same on every machine.

/** The most one formula may bring, and all formulas of one page together, in tokens (a letter or a
 *  command is one). */
export const FORMULA_TOKENS = 10_000;
export const PAGE_TOKENS = 30_000;

/** Bounds the formulas KaTeX draws from here on, for the life of the page: Markdown's, a
 *  notebook's, a Mermaid label's. Only those that define commands (`defines`) count; the rest
 *  are drawn as ever. Beyond the bound KaTeX's own error is thrown, so a formula shows its source. */
export function limitFormulas(katex, defines) {
  let page = 0;
  const brought = new WeakMap(); // per formula; null for one that defines nothing
  katex.renderToString("\\x", {
    macros: {
      // A command given as a function gets the expander: the way in to its class.
      "\\x": ({ constructor: { prototype: expander } }) => {
        const { _getExpansion, consumeArgs } = expander;
        // KaTeX's `expandOnce` looks a command up, takes its arguments, then writes both out.
        let next = null;
        expander._getExpansion = function (name) {
          next = null;
          const found = _getExpansion.call(this, name);
          next = found;
          return found;
        };
        expander.consumeArgs = function (...how) {
          const args = consumeArgs.apply(this, how);
          const body = next?.tokens;
          next = null;
          if (!body) return args;
          if (!brought.has(this)) brought.set(this, defines.test(this.lexer.input) ? 0 : null);
          const before = brought.get(this);
          if (before === null) return args;
          let n = body.length;
          // `#1` stands as `1`, `#`: the body is kept backwards.
          if (args.length) for (let i = n - 1; i > 0; i--) if (body[i].text === "#") n += args[body[--i].text - 1]?.length ?? 0;
          if (before + n > FORMULA_TOKENS || page + n > PAGE_TOKENS) throw new katex.ParseError("The commands this formula defines bring too much to draw");
          brought.set(this, before + n);
          page += n;
          return args;
        };
        return "";
      },
    },
  });
}
