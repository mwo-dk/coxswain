// The full guide's page (Manual.svelte) by section (`manual::sections`): what a translation
// coming in redraws, and the place on the page kept meanwhile.

/** The page's sections drawn: each `{ text, html }`; one whose text is the one in `before` is
 *  kept as it is, so a translation growing draws the section it is in and no other (#1339). */
export const draw = (before, texts, render) =>
  Promise.all(texts.map(async (text, i) => (before[i]?.text === text ? before[i] : { text, html: await render(text) })));

/** The section at the top of `article` (its children), and how far into it that is. Scrolling
 *  goes by whole pixels, so a section jumped to can begin a fraction of one below the top. */
export function place(article) {
  const top = article.getBoundingClientRect().top;
  const tops = [...article.children].map((s) => s.getBoundingClientRect().top);
  const i = Math.max(0, tops.filter((y) => y < top + 1).length - 1);
  return { i, into: top - tops[i] };
}

/** `article` scrolled to `place`, or to its section's end when that is nearer. */
export function keep(article, { i, into }) {
  const s = article.children[i]?.getBoundingClientRect();
  if (s) article.scrollTop += s.top + Math.min(into, Math.max(0, s.height - 1)) - article.getBoundingClientRect().top;
}

/** The section of `sections` that `anchor` is in: its heading's, or one a paragraph has
 *  (`<a id="…">`); -1 for none. */
export function sectionOf(sections, anchor) {
  const at = sections.findIndex((s) => s.anchor === anchor);
  return at >= 0 ? at : sections.findIndex((s) => s.text.includes(`id="${anchor}"`) || s.text.includes(`name="${anchor}"`));
}
