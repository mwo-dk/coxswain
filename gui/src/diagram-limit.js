// How much drawing a Mermaid diagram may take (#1541). Mermaid fits a label to its width by
// measuring it on the page: a line once per word, and a word wider than the line once per letter,
// splitting what is left of the word into letters again for every line it takes (with
// `Intl.Segmenter`) and copying it for every letter. A label of one word of 49,000 letters held
// the window for minutes, and nothing on the page can stop Mermaid once it draws. So while it
// draws, its measures are counted, and so are the letters it splits words into: past either bound
// the next one throws, which ends the drawing. Counted, not timed, so a diagram looks the same on
// every machine. Diagrams are drawn one at a time, so each is counted on its own.

/** The longest diagram, as Mermaid's own `maxTextSize`. */
export const SOURCE_LETTERS = 50_000;
/** How often Mermaid may measure a text or a shape for one diagram, and for all of one page's.
 *  The largest diagrams Mermaid draws take far fewer: a class diagram of 470 classes (50,000
 *  characters) 14,600, and 33 seconds in Chromium; a flowchart of 499 boxes of seven words
 *  (Mermaid's 500 edges) 6,600; a sequence diagram of 1,050 messages 1,100. */
export const DIAGRAM_MEASURES = 40_000;
export const PAGE_MEASURES = 160_000;
/** How many letters Mermaid may split words wider than their line into, for one diagram and for
 *  one page. Words that fit take none; a word of 300 letters about 3,600, so a diagram may hold
 *  some 27 of them; one of 8,000 letters 2.5 million (12 seconds). */
export const DIAGRAM_SPLIT = 100_000;
export const PAGE_SPLIT = 400_000;

/** The diagram being drawn: what it has used so far, and whether it went past a bound. */
let now = null;
let page = { measures: 0, split: 0 };
/** The drawing before the next, done or failed. */
let queue = Promise.resolve();

/** The page's diagrams counted from here on. */
export const newDiagrams = () => void (page = { measures: 0, split: 0 });

/** Counts `n` of `what` for the diagram being drawn; throws past a bound. */
function count(what, n, most, pageMost) {
  if (!now) return;
  now[what] += n;
  page[what] += n;
  if (now[what] > most || page[what] > pageMost) {
    now.over = true;
    throw new RangeError("This diagram takes too much to draw");
  }
}

/** Counts, while a diagram is drawn, the texts and shapes Mermaid measures (`text` is
 *  `SVGTextContentElement.prototype`, `shape` `SVGGraphicsElement.prototype`) and the letters it
 *  splits words into (`segmenter`, `Intl.Segmenter.prototype`), for the life of the page. */
export function limitMeasures(text, shape, segmenter) {
  for (const [proto, name] of [[text, "getComputedTextLength"], [shape, "getBBox"]]) {
    const measure = proto[name];
    proto[name] = function (...how) {
      count("measures", 1, DIAGRAM_MEASURES, PAGE_MEASURES);
      return measure.apply(this, how);
    };
  }
  // Without a segmenter Mermaid splits a word with `[...word]`, uncounted: the measures still are.
  if (!segmenter) return;
  const { segment } = segmenter;
  segmenter.segment = function (input) {
    count("split", String(input).length, DIAGRAM_SPLIT, PAGE_SPLIT);
    return segment.call(this, input);
  };
}

/** What `draw()` gives, Mermaid drawing the diagram `src`, after the diagrams asked for before it.
 *  Throws `tooLarge` for a diagram too long, before drawing, and for one that took too much, even
 *  should Mermaid have caught the bound and drawn on. */
export function measured(src, draw, tooLarge) {
  if (src.length > SOURCE_LETTERS) return Promise.reject(new Error(tooLarge));
  const mine = queue.then(async () => {
    const own = (now = { measures: 0, split: 0, over: false });
    try {
      const drawn = await draw();
      if (own.over) throw new Error(tooLarge);
      return drawn;
    } catch (e) {
      throw own.over ? new Error(tooLarge) : e;
    } finally {
      now = null;
    }
  });
  queue = mine.catch(() => {});
  return mine;
}
