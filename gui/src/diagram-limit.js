// How much drawing a Mermaid diagram may take (#1541). Mermaid fits a label to its width by
// measuring it on the page: a line once per word, and a word wider than the line once per letter,
// copying the rest of the word for each. A label of one word of 49,000 letters held the window for
// minutes, and nothing on the page can stop Mermaid once it draws. So a diagram's length and words
// are bounded before Mermaid reads it, and the texts it measures are counted while it draws.
// Counted, not timed, so a diagram looks the same on every machine.

/** The longest diagram, as Mermaid's own `maxTextSize`. */
export const SOURCE_LETTERS = 50_000;
/** The longest word a diagram may hold: one that long is measured a thousand times. A word is
 *  what Mermaid splits a label into: on a space or a line's end alone, as its Markdown labels are
 *  (its plain ones split on any space as well, `\s`, and so make no longer words). */
export const WORD_LETTERS = 1_000;
/** How often Mermaid may measure a text or a shape for one diagram, and for all of one page's: a
 *  flowchart of 300 boxes of seven words each, each joined to a box of its own, takes about 3,600
 *  texts and 1,200 shapes. */
export const DIAGRAM_MEASURES = 8_000;
export const PAGE_MEASURES = 32_000;

const longWord = new RegExp(`[^ \\n]{${WORD_LETTERS + 1}}`);
let diagram = 0;
let page = 0;
let drawing = 0;
let over = false;

/** The page's diagrams counted from here on. */
export const newDiagrams = () => void (page = 0);

/** Counts the measuring of texts and shapes (`text` is `SVGTextContentElement.prototype`, `shape`
 *  `SVGGraphicsElement.prototype`) while a diagram is drawn, for the life of the page; past the
 *  bound a measure throws, which ends the drawing. */
export function limitMeasures(text, shape) {
  for (const [proto, name] of [[text, "getComputedTextLength"], [shape, "getBBox"]]) {
    const measure = proto[name];
    proto[name] = function (...how) {
      if (drawing && (++diagram > DIAGRAM_MEASURES || ++page > PAGE_MEASURES)) {
        over = true;
        throw new RangeError("This diagram measures too much");
      }
      return measure.apply(this, how);
    };
  }
}

/** What `draw()` gives, Mermaid drawing the diagram `src`. Throws `tooLarge` for a diagram or a
 *  word too long, before drawing, and when the drawing measured too much. */
export async function measured(src, draw, tooLarge) {
  if (src.length > SOURCE_LETTERS || longWord.test(src)) throw new Error(tooLarge);
  drawing++;
  diagram = 0;
  over = false;
  try {
    return await draw();
  } catch (e) {
    throw over ? new Error(tooLarge) : e;
  } finally {
    drawing--;
  }
}
