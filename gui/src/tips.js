// When a feature tip (`coxswain_core::tips`) may stand on the status line: never with something
// under way, something said, or anything open, and only once the user has been idle. It takes
// neither the focus nor a key: a click reads it whole under Settings → Overview, where it is
// silenced; × or the next key puts it away.

const IDLE_MS = 20000;
const SIGNS = ["keydown", "pointerdown", "pointermove", "wheel", "scroll"];

/** Work that shows on the status line, by its place in `ui`. */
const WORK = ["job", "searchable", "media", "ebook", "work", "remote", "exporting", "viruses"];

/** Whether a tip has the status line to itself now. */
export const roomForTip = (ui) =>
  !ui.cfg?.pick && !ui.modal && !ui.status && !ui.cmd && ui.quick === null && !WORK.some((w) => ui[w]) && !ui.news.notices.some(isPressing);

/** A notice said in the status line; the rest waits under What's new. */
export const isPressing = (n) => !!(n.config_line || n.id.startsWith("error:") || n.image);

/** Asks for a tip (`ask`) now and then while the user is idle, and puts it in `ui.tip`. */
export function watchForTips(ui, ask) {
  let last = Date.now();
  const seen = () => (last = Date.now());
  for (const s of SIGNS) addEventListener(s, seen, { capture: true, passive: true });
  setInterval(() => {
    // What is done inside a frame (a PDF, a rendered document) is not heard here: with one on
    // show the user may be reading it.
    if (!document.hasFocus() || document.querySelector("iframe")) seen();
    if (Date.now() - last < IDLE_MS || ui.tip || !roomForTip(ui)) return;
    // Asked again after as long once more. An error: it could not be noted as shown, so it is not.
    seen();
    ask().then((tip) => (ui.tip = tip), () => {});
  }, 5000);
}
