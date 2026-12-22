// How much drawing a Mermaid diagram may take (#1541). Mermaid fits a label to its width by
// measuring it on the page: a line once per word, and a word wider than the line once per letter,
// splitting what is left of the word into letters again for every line it takes (with
// `Intl.Segmenter`) and copying it for every letter. A label of one word of 49,000 letters held
// the window for minutes, and nothing on the page can stop Mermaid once it draws. So while it
// draws, its measures are counted, those of a word letter by letter, the letters it splits words
// into and the letters it copies while it splits: past a bound the next measure or split throws,
// which ends the drawing. Counted, not timed, so a diagram looks the same on every machine.
// Diagrams are drawn one at a time, so each is counted on its own.

/** The longest diagram, as Mermaid's own `maxTextSize`. */
export const SOURCE_LETTERS = 50_000;
/** How often Mermaid may measure a text or a shape for one diagram, and for all of one page's.
 *  The largest diagrams Mermaid draws take far fewer: a class diagram of 470 classes (50,000
 *  characters) 14,600, and 33 seconds in Chromium; a flowchart of 499 boxes of seven words
 *  (Mermaid's 500 edges) 6,600; a sequence diagram of 1,050 messages 1,100. */
export const DIAGRAM_MEASURES = 30_000;
export const PAGE_MEASURES = 120_000;
/** How many of those measures may be of a word split letter by letter: real diagrams take few
 *  (the ones above none; a word of 2,500 letters some 2,900), and a diagram of words a little too
 *  wide for their box takes one for each of their letters. */
export const DIAGRAM_LETTER_MEASURES = 15_000;
export const PAGE_LETTER_MEASURES = 60_000;
/** How many letters Mermaid may split words wider than their line into, for one diagram and for
 *  one page. Words that fit take none; a word of 300 letters about 3,600, one of 2,500 letters
 *  240,000, one of 8,000 letters 2.5 million (12 seconds in Chromium). */
export const DIAGRAM_SPLIT = 1_000_000;
export const PAGE_SPLIT = 4_000_000;
/** How many letters Mermaid may copy while it measures, for one diagram and for one page. A
 *  measure copies the text measured, and while a word is split letter by letter, all of what is
 *  left of it: a word costs about half its length squared. A word of 2,500 letters copies 3.9
 *  million; one of 10,000 letters in a box 40,000 pixels wide (an `init` directive's
 *  `wrappingWidth`, so no line count bounds it) 50 million, and 9 seconds in Chromium. */
export const DIAGRAM_COPIES = 4_000_000;
export const PAGE_COPIES = 16_000_000;

/** How long one drawing may take before the next is let through: a guard against one that never
 *  ends (a wait that never comes back), far beyond what any diagram takes. */
export const HANG_MS = 120_000;

const counts = () => ({ measures: 0, letters: 0, split: 0, copies: 0 });
/** The diagram being drawn: what it has used so far, its page's counts, and whether it went past
 *  a bound. */
let now = null;
/** The counts of the page asked for last; each diagram keeps those of the page that asked for it. */
let page = counts();
/** The drawing before the next, done, failed or given up on. */
let queue = Promise.resolve();

/** The page's diagrams counted from here on; those already asked for count with the page before. */
export const newDiagrams = () => void (page = counts());

const MOST = { measures: [DIAGRAM_MEASURES, PAGE_MEASURES], letters: [DIAGRAM_LETTER_MEASURES, PAGE_LETTER_MEASURES], split: [DIAGRAM_SPLIT, PAGE_SPLIT], copies: [DIAGRAM_COPIES, PAGE_COPIES] };

/** Counts `n` of `what` for the diagram being drawn; throws past a bound. */
function count(what, n) {
  const [most, pageMost] = MOST[what];
  if (!now) return;
  now[what] += n;
  now.page[what] += n;
  if (now[what] > most || now.page[what] > pageMost) {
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
      count("measures", 1);
      // Mermaid splits words by the width of their text alone.
      if (now && name === "getComputedTextLength") {
        // What is left of a word being split, a letter less each time, and the text measured.
        if (now.left > 0) count("letters", 1);
        count("copies", now.left + (this.textContent?.length ?? 0));
        now.left = Math.max(0, now.left - 1);
      }
      return measure.apply(this, how);
    };
  }
  // Without a segmenter Mermaid splits a word with `[...word]`, uncounted: the measures still are.
  if (!segmenter) return;
  // Only counted, never changed, and only while a diagram is drawn: the documents' frame and the
  // manual's page run nothing else that splits text while Mermaid draws.
  const { segment } = segmenter;
  segmenter.segment = function (input) {
    const n = String(input).length;
    count("split", n);
    if (now) now.left = n;
    return segment.call(this, input);
  };
}

/** What `draw()` gives, Mermaid drawing the diagram `src`, after the diagrams asked for before it.
 *  Throws `tooLarge` for a diagram too long, before drawing, and for one that took too much, even
 *  should Mermaid have caught the bound and drawn on; `tooLong` for one not done after `hang` ms,
 *  and lets the next one through. */
export function measured(src, draw, tooLarge, tooLong = tooLarge, hang = HANG_MS) {
  if (src.length > SOURCE_LETTERS) return Promise.reject(new Error(tooLarge));
  const of = page;
  const mine = queue.then(async () => {
    const own = (now = { ...counts(), page: of, left: 0, over: false });
    let timer;
    const hung = new Promise((_, failed) => (timer = setTimeout(() => failed(new Error(tooLong)), hang)));
    try {
      const drawn = await Promise.race([draw(), hung]);
      if (own.over) throw new Error(tooLarge);
      return drawn;
    } catch (e) {
      throw own.over ? new Error(tooLarge) : e;
    } finally {
      clearTimeout(timer);
      // A drawing given up on leaves the count of the one after it alone when it ends.
      if (now === own) now = null;
    }
  });
  queue = mine.catch(() => {});
  return mine;
}
