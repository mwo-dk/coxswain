// How much a document's own commands may bring (#1529). KaTeX's `maxExpand` counts the uses of a
// command, not what each brings: `\def\a{xxx…}\a\a…` of 2 KB held the window for minutes. Here
// what each use brings is counted, its body and its arguments, in KaTeX's own expander.
// Counted, not timed, so a document looks the same on every machine.

/** The most one formula's own commands may bring, and those of all formulas of one page together.
 *  A letter is one, and so is a command of KaTeX's. */
export const FORMULA_TOKENS = 10_000;
export const PAGE_TOKENS = 50_000;
/** The longest formula drawn, as written, and all of one document together: one twice as long can
 *  take KaTeX four times as long. */
export const FORMULA_LETTERS = 10_000;
export const PAGE_LETTERS = 200_000;

/** Bounds the formulas KaTeX draws from here on, for the life of the page: Markdown's, a
 *  notebook's, a Mermaid label's. Only what a formula's own commands bring counts, not what KaTeX's
 *  do (`\implies` is a hundred tokens); a formula that defines none (`defines`) is drawn as ever.
 *  Beyond the bound KaTeX's own error is thrown, so a formula shows its source. */
export function limitFormulas(katex, defines) {
  let page = 0;
  // Mermaid alone says which output it wants. Its labels come in no other way, each more than once,
  // and one as long as it allows a diagram (50,000 letters) held the window for 37 seconds.
  const { renderToString } = katex;
  let labels = 0;
  katex.renderToString = (tex, how) => {
    if (how?.output) {
      if (tex.length > FORMULA_LETTERS || labels + tex.length > PAGE_LETTERS) throw new katex.ParseError("This formula is too long to draw");
      labels += tex.length;
    }
    return renderToString(tex, how);
  };
  const brought = new WeakMap(); // per formula; null for one that defines nothing
  katex.renderToString("\\x", {
    macros: {
      // A command given as a function gets the expander: the way in to its class.
      "\\x": ({ constructor: { prototype: expander } }) => {
        const { _getExpansion, consumeArgs } = expander;
        const own = (it, name) => Object.hasOwn(it.macros.current, name);
        // KaTeX's `expandOnce` looks a command up, takes its arguments, then writes both out.
        let next = null;
        expander._getExpansion = function (name) {
          next = null;
          const found = _getExpansion.call(this, name);
          next = own(this, name) ? found : null;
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
          // A token can be long: `\verb|…|`, a letter's accents, an unknown command, drawn as its name.
          const size = ({ text }) => (/^\\[a-zA-Z@]+$/.test(text) && this.isDefined(text) && !own(this, text) ? 1 : text.length);
          const all = (tokens) => tokens.reduce((n, token) => n + size(token), 0);
          const sizes = args.map(all);
          let n = all(body);
          // `#1` stands as `1`, `#`: the body is kept backwards.
          if (args.length) for (let i = body.length - 1; i > 0; i--) if (body[i].text === "#") n += sizes[body[--i].text - 1] ?? 0;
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
