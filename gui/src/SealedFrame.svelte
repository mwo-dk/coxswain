<script>
  // A sealed web view (docs/plugins/interactive.md, "Two kinds of view, negotiated"): a built-in
  // viewer's own page (Netron, draw.io) in a frame sandboxed to scripts alone, served by the
  // app's `sealed:` protocol at addresses of its session only (gui/src-tauri/src/sealed.rs). The
  // frame has no origin, so no storage, no reach into this page and none of the app's calls; its
  // policy lets it load and fetch from its session alone, so nothing it reads leaves the machine.
  // Its one other way out is a message, which reaches `onmessage` here, with `reply` to answer it.
  import { onMount } from "svelte";
  import { listen } from "@tauri-apps/api/event";
  import { invoke, keyString } from "./lib.js";
  import { fromFrame, escKept, frameLeft, frameGuard, leaveFrame, reclaim, stealing, STEALS, STEALS_SINCE_GIVEN } from "./frame-keys.js";
  import { ui, keyOf } from "./app.svelte.js";
  import { t } from "./i18n.svelte.js";

  /** `viewer`: a built-in viewer opened here by name ("drawio", `sealed_open`); `open`: instead,
   *  how a preview session's `web` block opens it (the documents' viewer, `preview_web`); or
   *  `opened`, the `{ token, url }` of a session's `web` view opened with it (Netron), which closes
   *  with its session. `onmessage(data, reply)`: a message from the frame. `failed(error)`: the view
   *  did not open. `light`: the frame draws in a light colour scheme whatever the theme (a web
   *  page, which expects a white page under it). `trusted`: a built-in viewer's page, whose
   *  app keys (keys.js) are pressed here; a plugin's page has only those that give the keys
   *  back. `held`: whether a plugin's page was given the keys and holds them now (a click on it or
   *  the key that gives it them); a built-in viewer's, never. `used`: when a plugin's page holding
   *  the keys was last used (a key pressed in it, a click on it), ms. */
  let { viewer = null, open = null, opened = null, title, onmessage, failed, light = false, trusted = false, token = $bindable(null), held = $bindable(false), used = $bindable(0) } = $props();

  let frame = $state();
  let box = $state();
  let url = $state("");
  /** The frame draws light or dark as its colour scheme says: the theme's. */
  const theme = getComputedStyle(document.documentElement).colorScheme.includes("dark") ? "dark" : "light";
  const scheme = $derived(light ? "light" : theme);

  // One session for the life of the frame: a new file is a new frame ({#key} at the caller).
  onMount(() => {
    if (opened) {
      token = opened.token;
      url = opened.url;
      return;
    }
    let closed = false;
    (open ? open() : invoke("sealed_open", { viewer })).then(
      (o) => {
        if (closed) return void invoke("sealed_close", { token: o.token });
        token = o.token;
        url = o.url;
      },
      (err) => failed?.(String(err?.message ?? err)),
    );
    return () => {
      closed = true;
      if (token) invoke("sealed_close", { token });
    };
  });

  const reply = (message, transfer) => frame?.contentWindow?.postMessage(message, "*", transfer);

  /** The keys back to the panels. A plugin's page may take the focus back by its own script
   *  (WebKit lets a frame call focus()): it turns inert first, and on the focus leaving it any
   *  other way (`frameLeft`, `frameGuard`), until a click on it or the key that gives it the keys. */
  const leave = () => leaveFrame(frame, box, trusted);

  /** One of the app's keys, pressed in the frame: Esc and the key that gives the preview the
   *  keys (`focus_preview`) give them back; the others are pressed here, where the frame sits,
   *  so the preview and the app have them as from any other part. A built-in viewer's page
   *  sends them (keys.js); a plugin's page could send any key it likes by message, so its keys
   *  come from Rust alone, taken before the page sees them (`sealed::app_keys`, `sealed-key`). */
  function pressed(init, handled) {
    if (!init) return;
    // A built-in viewer's page used this Esc (closed its find bar or a dialog): the keys stay.
    if (escKept(init, handled, trusted)) return;
    if (init.key === "Escape" || ui.cfg?.keymap[keyString(init)] === "focus_preview") leave();
    else box?.dispatchEvent(new KeyboardEvent("keydown", init));
  }

  function onwindowmessage(e) {
    if (!frame || e.source !== frame.contentWindow || !e.data || typeof e.data !== "object") return;
    // Only while the frame has the keys: a page that only shows could take the focus from a
    // field, or (a built-in viewer's flaw) press the app's keys unasked.
    if (e.data.sealedKey) {
      const init = fromFrame(e.data.sealedKey);
      if (trusted) return void (document.activeElement === frame && pressed(init, e.data.handled));
      // A plugin's page: its keys come from Rust; should they not (no hold on GTK's keys), its
      // Esc and the key that gives the keys back still give them back, and nothing else.
      if (init && document.activeElement === frame && (init.key === "Escape" || ui.cfg?.keymap[keyString(init)] === "focus_preview")) leave();
      return;
    }
    onmessage?.(e.data, reply);
  }

  /** A click on a plugin's inert page (it falls through to the box): the page gets the keys. The
   *  press's own focus change is stopped, or it would move the focus on to the box and the page
   *  would turn inert again. A page that cannot take the focus stays inert. */
  function wake(e) {
    if (!frame?.inert) return;
    e.preventDefault();
    frame.inert = false;
    frame.focus();
    if (document.activeElement !== frame) frame.inert = true;
    else (given = 0), (used = Date.now());
  }

  // A plugin's page with the keys: the app's keys are taken before they reach it (`sealed::app_keys`).
  const tell = () => {
    if (trusted) return;
    const was = held;
    held = !trusted && !!frame && !frame.inert && document.activeElement === frame;
    // Given the keys (a click, the key that gives them): its count of steals starts again.
    if (held && !was) (given = 0), (used = Date.now());
    if (token && !stolen) invoke("sealed_held", { token, held }).catch(() => {});
  };
  // Known to Rust from the start: Esc tells every plugin view to give the keys back.
  $effect(() => void (token && frame && tell()));
  /** When the page last took the focus by itself; after a few in a few seconds the view closes
   *  (`stealing`): each steal blurs whatever had the focus (a rename field, a menu). */
  let steals = [];
  /** Steals since the user last gave the page the keys: a slow loop is closed too. */
  let given = 0;
  let stolen = $state(false);
  function stole() {
    steals = stealing(steals, Date.now());
    given += 1;
    if (steals.length < STEALS && given < STEALS_SINCE_GIVEN) return;
    stolen = true;
    held = false;
    url = "";
    invoke("sealed_held", { token, held: null }).catch(() => {});
    if (token) invoke("sealed_close", { token });
  }
  /** Where the focus was before the page took it by itself: it goes back there. */
  let outside = null;
  /** Every focus change around the frame: a page that took the focus by itself gives it back
   *  (`reclaim`), it is inert unless it holds the focus (`frameGuard`), and Rust hears whether it
   *  holds the keys (`tell`). */
  function focusMoved() {
    if (trusted) return;
    frameGuard(frame, document.activeElement, trusted);
    // After this focus change is done: WebKit ignores a focus() made while one is under way.
    // A microtask still runs before the next task, so before any key reaches the page.
    queueMicrotask(() => {
      if (reclaim(frame, box, outside, trusted, document)) stole();
      tell();
    });
  }
  onMount(() => {
    if (trusted) return;
    const seen = (e) => e.target !== frame && e.target !== box && (outside = e.target);
    // The focus went nowhere (the page's body): nothing to give it back to.
    const gone = (e) => !e.relatedTarget && e.target !== frame && (outside = null);
    document.addEventListener("focusin", seen, true);
    document.addEventListener("focusout", gone, true);
    // Whether the last `sealed-leave` gave the keys back here: the Esc Rust sends after it is then
    // spent.
    let leftByEsc = false;
    const left = listen("sealed-leave", () => {
      leftByEsc = !!box?.contains(document.activeElement);
      if (leftByEsc) leave();
    });
    const keys = listen("sealed-key", (e) => {
      if (!token || e.payload?.token !== token) return;
      const init = fromFrame(e.payload.key);
      // Rust took it for the page, but the focus has moved on since: the key is the app's where
      // the focus is, and the page keeps nothing. Not an Esc whose `sealed-leave` (sent just
      // before it) gave the keys back here, which pressed again would close the preview, and not
      // the key that gives the keys back, which does nothing else.
      const spent = leftByEsc && init?.key === "Escape";
      leftByEsc = false;
      if (document.activeElement !== frame) {
        const back = spent || (init && ui.cfg?.keymap[keyString(init)] === "focus_preview");
        if (init && !back) (document.activeElement ?? document.body).dispatchEvent(new KeyboardEvent("keydown", init));
        return void tell();
      }
      used = Date.now();
      pressed(init);
    });
    // Any other key pressed in the page while it holds them: it is in use.
    const busy = listen("sealed-busy", (e) => token && e.payload?.token === token && (used = Date.now()));
    return () => {
      document.removeEventListener("focusin", seen, true);
      document.removeEventListener("focusout", gone, true);
      left.then((f) => f());
      keys.then((f) => f());
      busy.then((f) => f());
      if (token) invoke("sealed_held", { token, held: null }).catch(() => {});
    };
  });
</script>

<svelte:window onmessage={onwindowmessage} onblur={focusMoved} onfocus={focusMoved} />

<!-- svelte-ignore a11y_no_noninteractive_tabindex -->
<!-- svelte-ignore a11y_no_static_element_interactions -->
<div class="box" bind:this={box} tabindex="-1" onmousedown={wake} onfocusin={focusMoved} onfocusout={(e) => (frameLeft(frame, e, trusted), !trusted && tell())}>
  {#if stolen}
    <p class="stolen">{t("preview.web_stole")}</p>
  {:else if url}
    <iframe bind:this={frame} inert={!trusted} style:color-scheme={scheme} sandbox="allow-scripts" referrerpolicy="no-referrer" src={url} {title}></iframe>
    <!-- The keys into the page and out of it (#1511): a click in it takes every key. -->
    <p class="keys">{t("preview.web_keys", { key: keyOf("focus_preview") || "–" })}</p>
  {/if}
</div>

<style>
  .box {
    width: 100%;
    height: 100%;
    flex: 1;
    min-height: 0;
    display: flex;
    flex-direction: column;
    outline: none;
  }
  iframe {
    width: 100%;
    flex: 1;
    min-height: 0;
    border: 0;
    display: block;
  }
  .stolen {
    margin: 0;
    padding: 1em;
  }
  .keys {
    margin: 0;
    padding: 2px 4px;
    font-size: 0.85em;
    color: var(--hidden-fg);
  }
</style>
