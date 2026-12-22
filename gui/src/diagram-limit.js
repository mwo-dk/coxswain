// How much drawing a Mermaid diagram may take (#1541). Mermaid fits a label to its width by
// measuring it on the page: a line once per word, and a word wider than the line once per letter,
// copying the rest of the word for each. A label of one word of 49,000 letters held the window for
// minutes, and nothing on the page can stop Mermaid once it draws. So a diagram's words are bounded
// before Mermaid reads it, and the texts it measures are counted while it draws. Counted, not
// timed, so a diagram looks the same on every machine.

/** The longest word, letters without a space, a diagram may hold: one that long is measured a
 *  thousand times. */
export const WORD_LETTERS = 1_000;
/** How often Mermaid may measure a text for one diagram, and for all of one page's: a flowchart of
 *  300 boxes of seven words each takes about 3,600. */
export const DIAGRAM_MEASURES = 5_000;
export const PAGE_MEASURES = 20_000;

const longWord = new RegExp(`\\S{${WORD_LETTERS + 1}}`);
let diagram = 0;
let page = 0;
let drawing = 0;
let over = false;

/** The page's diagrams counted from here on. */
export const newDiagrams = () => void (page = 0);

/** Counts the measuring of texts (`proto` is `SVGTextContentElement.prototype`) while a diagram
 *  is drawn, for the life of the page; past the bound a measure throws, which ends the drawing. */
export function limitMeasures(proto) {
  const { getComputedTextLength } = proto;
  proto.getComputedTextLength = function () {
    if (drawing && (++diagram > DIAGRAM_MEASURES || ++page > PAGE_MEASURES)) {
      over = true;
      throw new RangeError("This diagram measures too many texts");
    }
    return getComputedTextLength.call(this);
  };
}

/** What `draw()` gives, Mermaid drawing the diagram `src`. Throws `tooLarge` for a word too long,
 *  before drawing, and when the drawing measured too many texts. */
export async function measured(src, draw, tooLarge) {
  if (longWord.test(src)) throw new Error(tooLarge);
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
