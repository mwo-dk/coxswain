// The app's keys pressed in the documents' viewer (#1570). The viewer (gui/sealed/docs) runs in a
// sealed frame, which takes every key while it has the focus. It hands the app's own keys to the
// page by message (`appKey`); the page takes only those (`fromFrame`) and presses them where the
// frame sits, so they reach the preview and the app as from any other part of it. Scrolling keys
// (the arrows, Space, PgUp, PgDn, Home, End) and Tab, from link to link and then out of the
// frame, stay in the frame.

const KEYS = /^(Escape|ContextMenu|F([1-9]|1[0-2]))$/;
const FLAGS = ["ctrlKey", "shiftKey", "altKey", "metaKey"];

/** In the frame: the key the user pressed, as a message to the page, when it is the app's: Esc
 *  (gives the keys back), the function keys and the menu key with any modifier, and Ctrl+Tab;
 *  else null. Whether it is held down (`repeat`) goes with it. */
export function appKey(e) {
  // Only a key the user pressed: nothing the page itself could make up.
  if (!e.isTrusted || e.isComposing || !(KEYS.test(e.key) || (e.key === "Tab" && e.ctrlKey))) return null;
  return { key: e.key, code: e.code, repeat: !!e.repeat, ...Object.fromEntries(FLAGS.map((f) => [f, !!e[f]])) };
}

/** In the page: a key the frame sent, as a `KeyboardEvent`'s init, when it is one `appKey` sends;
 *  anything else the frame says is no key (null). */
export function fromFrame(k) {
  if (!k || typeof k !== "object" || typeof k.key !== "string") return null;
  const flags = Object.fromEntries(FLAGS.map((f) => [f, k[f] === true]));
  if (!(KEYS.test(k.key) || (k.key === "Tab" && flags.ctrlKey))) return null;
  const code = typeof k.code === "string" && /^[A-Za-z0-9]{0,20}$/.test(k.code) ? k.code : "";
  // Held down: the app's guards against a repeated key (a held Enter, F8) hold here too.
  return { key: k.key, code, repeat: k.repeat === true, ...flags, bubbles: true, cancelable: true };
}
