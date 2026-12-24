// The app's keys pressed in a sealed view (#1570, #1511). The frame takes every key while it has
// the focus; the script the protocol puts first in each of its pages (gui/sealed/keys.js) hands
// the app's own keys to this page by message (`{ sealedKey }`), and this page takes only those
// (`fromFrame`): Esc, the function keys and the menu key with any modifier, and Ctrl+Tab.

const KEYS = /^(Escape|ContextMenu|F([1-9]|1[0-2]))$/;
const FLAGS = ["ctrlKey", "shiftKey", "altKey", "metaKey"];

/** A key the frame sent, as a `KeyboardEvent`'s init, when it is one keys.js sends; anything
 *  else the frame says is no key (null). */
export function fromFrame(k) {
  if (!k || typeof k !== "object" || typeof k.key !== "string") return null;
  const flags = Object.fromEntries(FLAGS.map((f) => [f, k[f] === true]));
  if (!(KEYS.test(k.key) || (k.key === "Tab" && flags.ctrlKey))) return null;
  const code = typeof k.code === "string" && /^[A-Za-z0-9]{0,20}$/.test(k.code) ? k.code : "";
  // Held down: the app's guards against a repeated key (a held Enter, F8) hold here too.
  return { key: k.key, code, repeat: k.repeat === true, ...flags, bubbles: true, cancelable: true };
}

/** The focus left a sealed view's frame (`focusout` on its box, `e`): a plugin's page (not
 *  `trusted`) turns inert, however the focus left (Esc, a click elsewhere, Tab), so its own
 *  script cannot take the keys back; only a click on it or the key that gives it the keys
 *  wakes it (SealedFrame.svelte). */
export function frameLeft(frame, e, trusted) {
  if (!trusted && frame && e.target === frame) frame.inert = true;
}

/** A plugin's page (not `trusted`) turns inert unless it holds the focus now (`active`): checked
 *  on every focus change around it, as a second guard beside `frameLeft`. */
export function frameGuard(frame, active, trusted) {
  if (!trusted && frame && active !== frame) frame.inert = true;
}

/** The keys back to the panels from a sealed view (`box` holds its `frame`). A plugin's page
 *  turns inert first, whether or not a focus event follows. Blurring the frame itself leaves it
 *  the keys in WebKit: the focus comes out to the box first, then goes. */
export function leaveFrame(frame, box, trusted) {
  if (!trusted && frame) frame.inert = true;
  box?.focus();
  box?.blur();
}

/** A plugin's page took the focus by its own script: it holds the focus (`active`) while still
 *  inert, as only a click on it or the key that gives it the keys wakes it. WebKit lets a frame
 *  focus itself even then; the page's script and this check run on one thread, so the focus is
 *  taken back before any key reaches the page. */
export function frameStole(frame, active, trusted) {
  return !trusted && !!frame && active === frame && frame.inert === true;
}

/** The focus back from a plugin's page that took it by itself (`frameStole`): to where it was
 *  (`outside`), else, or when that cannot take it, out to the panels (`leaveFrame`). `doc`: the
 *  app's document. Run on every focus change around the frame; true when it took it back. */
export function reclaim(frame, box, outside, trusted, doc) {
  if (!frameStole(frame, doc.activeElement, trusted)) return false;
  if (outside?.isConnected && outside !== box && !box?.contains(outside)) outside.focus();
  if (doc.activeElement === frame) leaveFrame(frame, box, trusted);
  return true;
}

/** A page that takes the focus this many times within `STEAL_SPAN` ms is closed (#1639), and so
 *  is one that takes it `STEALS_SINCE_GIVEN` times, however slowly, since the user last gave it
 *  the keys (a click on it). */
export const STEALS = 3;
export const STEAL_SPAN = 5000;
export const STEALS_SINCE_GIVEN = 5;

/** A plugin's page that holds the keys counts as used for this long after a key pressed in it or
 *  a click on it (#1510): past it, the preview's keys are the panels' again. */
export const IN_USE = 60000;

/** The times of a page's steals (`times`, ms) with one more at `now`, the older than
 *  `STEAL_SPAN` dropped: the view closes when `STEALS` remain. */
export const stealing = (times, now) => [...times.filter((t) => now - t < STEAL_SPAN), now];

/** Whether an Esc pressed in a frame leaves the keys there: only a built-in viewer's page that
 *  used it (keys.js `handled`: it closed its find bar or a dialog). A plugin's Esc always gives
 *  them back, whatever its page says. */
export const escKept = (init, handled, trusted) => init?.key === "Escape" && handled === true && trusted === true;
