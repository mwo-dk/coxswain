// How much drawing a Mermaid diagram may take. Mermaid 13 measures its labels from font tables, not
// on the page, and bounds its own synchronous work (nodes, edges, layout steps, output size): past
// a bound it stops with its own message. What is left here: a diagram longer than Mermaid allows is
// refused before it is drawn (*Too large to preview*), diagrams are drawn one at a time, and a
// drawing that never comes back (an async wait, which Mermaid's bounds cannot end) is given up on
// after `HANG_MS` (*Took too long*), so it does not block the next.

/** The longest diagram, as Mermaid's own `maxTextSize`. */
export const SOURCE_LETTERS = 50_000;

/** How long one drawing may take before the next is let through: a guard against one that never
 *  ends (a wait that never comes back), far beyond what any diagram takes. */
export const HANG_MS = 120_000;

/** The drawing before the next, done, failed or given up on. */
let queue = Promise.resolve();

/** What `draw()` gives, Mermaid drawing the diagram `src`, after the diagrams asked for before it.
 *  Throws `tooLarge` for a diagram too long, before drawing; `tooLong` for one not done after
 *  `hang` ms, and lets the next one through. */
export function drawDiagram(src, draw, tooLarge, tooLong = tooLarge, hang = HANG_MS) {
  if (src.length > SOURCE_LETTERS) return Promise.reject(new Error(tooLarge));
  const mine = queue.then(async () => {
    let timer;
    const hung = new Promise((_, failed) => (timer = setTimeout(() => failed(new Error(tooLong)), hang)));
    try {
      return await Promise.race([draw(), hung]);
    } finally {
      clearTimeout(timer);
    }
  });
  queue = mine.catch(() => {});
  return mine;
}
