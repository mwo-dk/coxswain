// The app's keys in a sealed view (#1570, #1511). The protocol puts this script first in every
// page of a view (gui/src-tauri/src/sealed.rs, `with_keys`), before the page's own: a frame takes
// every key while it has the focus, so this hands the app's own keys to the app's page by message
// (`{ sealedKey }`), which takes only those (`fromFrame`, gui/src/frame-keys.js). They are Esc
// (gives the keys back), the function keys and the menu key with any modifier, and Ctrl+Tab.
// Scrolling keys, Tab and typing stay in the frame. A built-in viewer's page has them all; a
// plugin's page only those that give the keys back (SealedFrame.svelte).
(() => {
  const KEYS = /^(Escape|ContextMenu|F([1-9]|1[0-2]))$/;
  const FLAGS = ["ctrlKey", "shiftKey", "altKey", "metaKey"];
  // Taken now, before the page's own script could put another in its place.
  const to = parent;
  const post = (m) => to.postMessage(m, "*");
  /** The key the user pressed, when it is the app's; else null. */
  const appKey = (e) => {
    // Only a key the user pressed: nothing the page's own script made up.
    if (!e.isTrusted || e.isComposing || !(KEYS.test(e.key) || (e.key === "Tab" && e.ctrlKey))) return null;
    return { key: e.key, code: e.code, repeat: !!e.repeat, ...Object.fromEntries(FLAGS.map((f) => [f, !!e[f]])) };
  };
  // On the window, while capturing, and first: no listener of the page's runs before it.
  addEventListener(
    "keydown",
    (e) => {
      const key = appKey(e);
      if (!key) return;
      e.preventDefault();
      e.stopImmediatePropagation();
      post({ sealedKey: key });
    },
    true,
  );
})();
