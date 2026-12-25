<script>
  // A plugin's own web page (#1507): on WebKitGTK, the one engine that runs plugins' pages, it has
  // a web view of its own laid over this place (gui/src-tauri/src/plugin_page.rs), so a page that
  // loops for ever stops only itself: a watchdog ends it, and this says so and offers to open it
  // again. This keeps the view on its place, and hides it while anything of this page (a menu, a
  // dialog) lies over the place. Its messages come as `plugin-page` events; `onmessage(data, user,
  // reply)` gets them, `user` when the user was in the page (#1426). Keys (#1511): the page is
  // inert until a click on it or the key that gives the preview the keys (`focus_preview`, which
  // App.svelte sends here by `data-plugin-page`); Esc and that key give them back. The app's other
  // keys, taken in Rust before the page sees them, are pressed here (`key`), and a page that keeps
  // taking the keys by itself is closed there (`stole`, #1639).
  import { onMount, tick } from "svelte";
  import { listen } from "@tauri-apps/api/event";
  import { invoke, keyString } from "./lib.js";
  import { fromFrame } from "./frame-keys.js";
  import { overlaid, kept } from "./plugin-page.js";
  import { ui, keyOf } from "./app.svelte.js";
  import { t } from "./i18n.svelte.js";

  let { opened, title, onmessage } = $props();

  let box = $state();
  let spot = $state();
  let again = $state();
  /** The page's number while it is shown (`plugin_page_show`), 0 before. */
  let page = $state(0);
  let stopped = $state(false);
  /** Closed for taking the keys by itself again and again. */
  let stole = $state(false);
  let failed = $state("");
  let held = false;
  let last = "";
  /** The place went (the user left the file): a page shown after that is stopped at once. */
  let destroyed = false;

  /** Where the page goes, and whether it shows: not while a menu, dialog or popover of the app is
   *  open (`overlaid`), nor while anything else lies over any of nine points of its place, nor
   *  when its place is out of sight. */
  function placeOf() {
    if (!spot || document.hidden || overlaid(ui.modal, document)) return { x: 0, y: 0, w: 1, h: 1, shown: false };
    const r = spot.getBoundingClientRect();
    const place = { x: Math.round(r.left), y: Math.round(r.top), w: Math.round(r.width), h: Math.round(r.height), shown: r.width > 2 && r.height > 2 };
    if (place.shown) {
      for (const fx of [0, 0.5, 1]) {
        for (const fy of [0, 0.5, 1]) {
          if (document.elementFromPoint(r.left + 1 + fx * (r.width - 2), r.top + 1 + fy * (r.height - 2)) !== spot) place.shown = false;
        }
      }
    }
    return place;
  }

  /** The latest start: a page an earlier one gave is stopped, as one given after the place went. */
  let starts = 0;
  /** Pages ended before their start heard their number. */
  const endedEarly = new Set();
  function start() {
    const mine = ++starts;
    stopped = false;
    stole = false;
    failed = "";
    last = "";
    page = 0;
    tick().then(() =>
      invoke("plugin_page_show", { token: opened.token, url: opened.url, place: placeOf() }).then(
        (p) => {
          page = kept(p, () => destroyed || mine !== starts, (p) => invoke("plugin_page_stop", { page: p })) || page;
          // Ended before this heard its number (no place for it): said so here.
          if (page === p && endedEarly.has(p)) (stopped = true), (page = 0);
        },
        (err) => (failed = String(err?.message ?? err)),
      ),
    );
  }

  /** The keys back to the panels. */
  function leave() {
    if (page) invoke("plugin_page_focus", { page, take: false });
    box?.focus();
    box?.blur();
  }

  onMount(() => {
    start();
    let frame = requestAnimationFrame(function follow() {
      if (page && !stopped) {
        const place = placeOf();
        const now = JSON.stringify(place);
        if (now !== last) (last = now), invoke("plugin_page_place", { page, place });
      }
      frame = requestAnimationFrame(follow);
    });
    const heard = listen("plugin-page", ({ payload: p }) => {
      if (p?.kind === "stopped" && p.page !== page) endedEarly.add(p.page);
      if (!p || p.page !== page) return;
      if (p.kind === "held") held = p.held;
      else if (p.kind === "left") (held = false), box?.focus(), box?.blur();
      else if (p.kind === "stopped") {
        const had = p.held === true || held || box?.contains(document.activeElement);
        held = false;
        stopped = true;
        stole = p.stole === true;
        page = 0;
        // The user was in it: Enter opens it again at once.
        if (had) tick().then(() => again?.focus());
      } else if (p.kind === "key") {
        // One of the app's keys, pressed in the page: Esc and the key that gives the preview the
        // keys give them back; the others are pressed here, where the page sits.
        const init = fromFrame(p.key);
        if (!init) return;
        if (init.key === "Escape" || ui.cfg?.keymap[keyString(init)] === "focus_preview") return leave();
        box?.dispatchEvent(new KeyboardEvent("keydown", init));
        // The key put the focus in a field of the app's (a path to type, with no dialog to hide the
        // page): the keys go there too, now and once the key's work is done.
        const moved = () => page && document.activeElement && document.activeElement !== document.body && !box?.contains(document.activeElement) && invoke("plugin_page_focus", { page, take: false });
        moved();
        tick().then(moved);
      } else if (p.kind === "message" && p.data && typeof p.data === "object") {
        // Esc and the key that gives the preview the keys give them back; a plugin's page gets
        // none of the app's other keys.
        // The app's keys come from Rust (`key`), before the page sees them: one the page posts
        // itself (keys.js, or made up) is nothing.
        if (p.data.sealedKey) return;
        const at = page;
        onmessage?.(p.data, p.user === true, (message) => at === page && invoke("plugin_page_reply", { page: at, message }));
      }
    });
    return () => {
      destroyed = true;
      cancelAnimationFrame(frame);
      heard.then((f) => f());
      if (page) invoke("plugin_page_stop", { page });
    };
  });
</script>

<!-- svelte-ignore a11y_no_noninteractive_tabindex -->
<div class="box" bind:this={box} tabindex="-1" aria-label={title}>
  {#if stopped}
    <!-- Enter and Space are the button's own: neither the preview's keys nor the panels' see them. -->
    <!-- svelte-ignore a11y_no_noninteractive_element_interactions -->
    <p class="more" onkeydown={(e) => (e.key === "Enter" || e.key === " ") && e.stopPropagation()}>{t(stole ? "preview.web_stole" : "preview.web_stopped")} <button bind:this={again} data-plugin-again onclick={start}>{t("preview.web_again")}</button> <kbd>Enter</kbd></p>
  {:else if failed}
    <p class="more">{failed}</p>
  {:else}
    <div class="spot" bind:this={spot} data-plugin-page={page || null}></div>
  {/if}
  <p class="keys">{t("preview.web_keys", { key: keyOf("focus_preview") || "–" })}</p>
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
  .spot {
    flex: 1;
    min-height: 0;
  }
  .more {
    color: var(--hidden-fg);
    font-size: 0.85em;
  }
  .keys {
    margin: 0;
    padding: 2px 4px;
    font-size: 0.85em;
    color: var(--hidden-fg);
  }
</style>
