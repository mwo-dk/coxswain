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

/** The keys back to the panels from a built-in viewer's frame inside `box`. Blurring the frame
 *  itself leaves it the keys in WebKit: the focus comes out to the box first, then goes. */
export function leaveFrame(box) {
  box?.focus();
  box?.blur();
}

/** Whether an Esc pressed in a built-in viewer's frame leaves the keys there: only when its page
 *  used it (keys.js `handled`: it closed its find bar or a dialog). */
export const escKept = (init, handled) => init?.key === "Escape" && handled === true;
