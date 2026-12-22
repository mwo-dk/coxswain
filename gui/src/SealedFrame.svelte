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
  import { fromFrame, escKept, frameLeft, frameGuard, leaveFrame, reclaim } from "./frame-keys.js";
  import { ui, keyOf } from "./app.svelte.js";
  import { t } from "./i18n.svelte.js";

  /** `viewer`: a built-in viewer opened here by name ("drawio", `sealed_open`); `open`: instead,
   *  how a preview session's `web` block opens it (the documents' viewer, `preview_web`); or
   *  `opened`, the `{ token, url }` of a session's `web` view opened with it (Netron), which closes
   *  with its session. `onmessage(data, reply)`: a message from the frame. `failed(error)`: the view
   *  did not open. `light`: the frame draws in a light colour scheme whatever the theme (a web
   *  page, which expects a white page under it). `trusted`: a built-in viewer's page, whose
   *  app keys (keys.js) are pressed here; a plugin's page has only those that give the keys
   *  back. */
  let { viewer = null, open = null, opened = null, title, onmessage, failed, light = false, trusted = false, token = $bindable(null) } = $props();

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

  /** One of the app's keys, pressed in the frame (keys.js): Esc and the key that gives the
   *  preview the keys (`focus_preview`) give them back; a built-in viewer's others are pressed
   *  here, where the frame sits, so the preview and the app have them as from any other part.
   *  A plugin's page could send any key it likes by message, so it gets none of those. */
  function pressed(init, handled) {
    if (!init) return;
    // A built-in viewer's page used this Esc (closed its find bar or a dialog): the keys stay.
    if (escKept(init, handled, trusted)) return;
    if (init.key === "Escape" || ui.cfg?.keymap[keyString(init)] === "focus_preview") leave();
    else if (trusted) box?.dispatchEvent(new KeyboardEvent("keydown", init));
  }

  function onwindowmessage(e) {
    if (!frame || e.source !== frame.contentWindow || !e.data || typeof e.data !== "object") return;
    // Only while the frame has the keys: a page that only shows could take the focus from a
    // field, or (a built-in viewer's flaw) press the app's keys unasked.
    if (e.data.sealedKey) return void (document.activeElement === frame && pressed(fromFrame(e.data.sealedKey), e.data.handled));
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
  }

  // A plugin's page with the keys: Esc is taken before it reaches the page (`sealed::esc_leaves`).
  const held = () => !trusted && !!frame && document.activeElement === frame;
  const tell = () => invoke("sealed_held", { held: held() }).catch(() => {});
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
      reclaim(frame, box, outside, trusted, document);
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
    const left = listen("sealed-leave", () => box?.contains(document.activeElement) && leave());
    return () => {
      document.removeEventListener("focusin", seen, true);
      document.removeEventListener("focusout", gone, true);
      left.then((f) => f());
      invoke("sealed_held", { held: false }).catch(() => {});
    };
  });
</script>

<svelte:window onmessage={onwindowmessage} onblur={focusMoved} onfocus={focusMoved} />

<!-- svelte-ignore a11y_no_noninteractive_tabindex -->
<!-- svelte-ignore a11y_no_static_element_interactions -->
<div class="box" bind:this={box} tabindex="-1" onmousedown={wake} onfocusin={focusMoved} onfocusout={(e) => (frameLeft(frame, e, trusted), !trusted && tell())}>
  {#if url}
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
  .keys {
    margin: 0;
    padding: 2px 4px;
    font-size: 0.85em;
    color: var(--hidden-fg);
  }
</style>
