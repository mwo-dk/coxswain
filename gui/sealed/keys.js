// The app's keys in a sealed view (#1570, #1511). The protocol puts this script first in every
// page of a view (gui/src-tauri/src/sealed.rs, `with_keys`), before the page's own: a frame takes
// every key while it has the focus, so this hands the app's own keys to the app's page by message
// (`{ sealedKey }`), which takes only those (`fromFrame`, gui/src/frame-keys.js). They are Esc
// (gives the keys back), the function keys and the menu key with any modifier, and Ctrl+Tab.
// Scrolling keys, Tab and typing stay in the frame. A built-in viewer's page has them all. A
// plugin's page gets no key of the app's: its own web view takes them before WebKit hands them to
// it (gui/src-tauri/src/plugin_page.rs); what this script says from a plugin's page counts only as
// Esc or the key that gives the keys back, and only gives them back (PluginPage.svelte).
// Esc goes to the page first, so a viewer's find bar or dialog still closes on it: it is posted
// once the page is done with it, saying whether the page did something with it (`handled`: it
// called preventDefault or changed itself). Only a built-in viewer keeps the keys then, and a
// second Esc in a row gives them back all the same.
// A plugin's page has a web view of its own on WebKitGTK (gui/src-tauri/src/plugin_page.rs), with
// no frame above it: its parent is itself. There every message it posts (its own, and the keys
// here) goes on to that view's one handler, which hands it to the app; only those the page
// really posted, no event a script made up. (Its script can call the handler itself all the same:
// everything it sends is untrusted, and whether the user was in the page is told by the app,
// not by the page.) Being its own parent, the page also hears what it posts itself.
(() => {
  const handler = typeof self !== "undefined" && self === top ? self.webkit?.messageHandlers?.coxswain : null;
  if (!handler) return;
  const send = handler.postMessage.bind(handler);
  const json = JSON.stringify;
  addEventListener(
    "message",
    (e) => {
      if (!e.isTrusted || e.source !== self) return;
      try {
        send(json(e.data));
      } catch {
        // Not a message as JSON can say it: nothing is sent.
      }
    },
    true,
  );
})();
(() => {
  const KEYS = /^(Escape|ContextMenu|F([1-9]|1[0-2]))$/;
  const FLAGS = ["ctrlKey", "shiftKey", "altKey", "metaKey"];
  // Taken now, before the page's own script could put another in its place.
  const to = parent;
  const later = setTimeout;
  const Watch = typeof MutationObserver === "function" ? MutationObserver : null;
  const post = (m) => to.postMessage(m, "*");
  /** The key the user pressed, when it is the app's; else null. */
  const appKey = (e) => {
    // Only a key the user pressed: nothing the page's own script made up.
    if (!e.isTrusted || e.isComposing || !(KEYS.test(e.key) || (e.key === "Tab" && e.ctrlKey))) return null;
    return { key: e.key, code: e.code, repeat: !!e.repeat, ...Object.fromEntries(FLAGS.map((f) => [f, !!e[f]])) };
  };
  // The last Esc was the page's: the next one in a row is the app's.
  let kept = false;
  /** Posts Esc after the page's own listeners have had it. */
  const escape = (e, key) => {
    const seen = Watch && new Watch(() => {});
    seen?.observe(document, { subtree: true, childList: true, attributes: true, characterData: true });
    later(() => {
      const changed = !!seen?.takeRecords().length;
      seen?.disconnect();
      const handled = !kept && (e.defaultPrevented || changed);
      kept = handled;
      post({ sealedKey: key, handled });
    });
  };
  // On the window, while capturing, and first: no listener of the page's runs before it.
  addEventListener(
    "keydown",
    (e) => {
      const key = appKey(e);
      if (key?.key !== "Escape") kept = false;
      if (!key) return;
      if (key.key === "Escape") return escape(e, key);
      e.preventDefault();
      e.stopImmediatePropagation();
      post({ sealedKey: key });
    },
    true,
  );
})();
