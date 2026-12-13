<script>
  // A preview drawn in blocks (`coxswain_core::preview`, gui/src-tauri/src/blocks.rs): one
  // session for the file shown, its view drawn by Block.svelte, events sent as the user picks,
  // presses and steps, and large blocks fetched only where they are on screen. Its keys come
  // from coxswain-core (`preview_keys`), the same as in the terminal app; its buttons are also in
  // the action menu (Shift+F10), F9 and F1 while it has the focus. Everything a view holds may
  // come from a plugin: it is drawn as text, never as HTML.
  import { onDestroy, tick, untrack } from "svelte";
  import { invoke, keyString } from "./lib.js";
  import { ui } from "./app.svelte.js";
  import { t } from "./i18n.svelte.js";
  import { buttonFor, buttonsOf, keyAct, isWeb, symbol } from "./blocks.js";
  import Block from "./Block.svelte";

  /** `opened`: what `preview_open` answered for this file (the door, Preview.svelte, opens it
   *  and hands it here). `web`: the sealed web view's snippet (#1348), given a `web` block. */
  let { opened, web = null } = $props();

  let view = $state.raw(null);
  let busy = $state(false);
  /** The question's menu, at the thing picked: { options, x, y }. */
  let asked = $state(null);
  /** A web address a link asks to open, shown whole first. */
  let link = $state(null);
  let said = $state("");
  let root = $state();
  let lastPick = null;
  /** The part a pick came from: it gets the focus back once the question is answered. */
  let pickedIn = null;
  let gone = false;

  const ctx = {
    get id() { return opened.id; },
    get gen() { return view?.generation ?? 0; },
    get web() { return web; },
    /** Fetched parts of large blocks, by generation, id and revision: kept while they stay. */
    stores: new Map(),
    /** The thing the view focuses when it comes: { block, target }. */
    focus: null,
    fetch(block, revision, want) {
      // While the view is busy, fetches follow its growth, not the user: they keep nothing alive.
      return invoke("preview_fetch", { id: opened.id, block, revision, want, redraw: busy }).catch((e) => {
        if (String(e) === "stale") send("view");
        else said = String(e);
        return null;
      });
    },
    send,
    /** A line on the preview's status line until the next view. */
    say(text) {
      said = text;
    },
    pick(block, target, el) {
      lastPick = el?.getBoundingClientRect?.() ?? null;
      pickedIn = el?.closest?.("[data-index]") ?? null;
      return send({ pick: [block, target] });
    },
    follow(l) {
      if (isWeb(l)) link = l;
      else send({ follow: l });
    },
  };

  async function send(event) {
    if (gone) return;
    let r;
    try {
      r = await invoke("preview_event", { id: opened.id, event });
    } catch (e) {
      said = String(e);
      return;
    }
    if (gone) return;
    if (r.next === "view") show(r.view);
    // shortcut: proposed edits (#1349) and a second file are not drawn yet; their parts add them.
    else if (r.next === "propose") said = r.summary;
    else if (r.next === "pick_file") said = r.prompt;
  }

  function show(v) {
    if (v?.generation !== view?.generation) ctx.stores.clear();
    view = v;
    said = "";
    ctx.focus = v?.focus ?? null;
    if (v?.ask) {
      const r = lastPick ?? root?.getBoundingClientRect();
      const box = root?.getBoundingClientRect();
      asked = { ...v.ask, x: r && box ? r.left - box.left : 0, y: r && box ? r.bottom - box.top : 0 };
      tick().then(() => root?.querySelector(".ask button")?.focus());
    } else asked = null;
    if (ctx.focus) tick().then(() => root?.querySelector(`[data-index="${ctx.focus.block}"]`)?.focus());
    // The buttons the menus show follow the view.
    if (root?.contains(document.activeElement)) offer();
  }

  $effect(() => {
    const o = opened;
    gone = false;
    ctx.stores.clear();
    untrack(() => show(o.view));
    return () => {
      gone = true;
      invoke("preview_close", { id: o.id });
    };
  });

  // Work going on by itself (a list filling): ticks, about four a second.
  $effect(() => {
    busy = !!view?.busy;
    if (!busy) return;
    const n = setInterval(() => send("tick"), 250);
    return () => clearInterval(n);
  });

  /** The view's buttons for Shift+F10, F9 and F1, while the preview has the focus. */
  function offer() {
    ui.preview = {
      help: opened.help,
      buttons: buttonsOf(view)
        .filter((b) => b.enabled)
        .map((b) => ({ label: b.label, key: b.key ?? "", run: () => press(b) })),
    };
  }
  function leave(e) {
    if (!root?.contains(e.relatedTarget)) ui.preview = null;
  }
  onDestroy(() => (ui.preview = null));

  /** A button pressed: one with a prompt asks for its line first, in its block. */
  function press(b) {
    if (b.prompt) {
      const el = root?.querySelector(`[data-button="${CSS.escape(b.id)}"]`);
      el?.click();
    } else send({ press: [b.id, null] });
  }

  function keydown(e) {
    const k = keyString(e);
    if (!k) return;
    if (link && k === "Esc") {
      e.preventDefault();
      e.stopPropagation();
      link = null;
      return;
    }
    if (asked) {
      if (k === "Esc") {
        e.preventDefault();
        e.stopPropagation();
        asked = null;
        pickedIn?.focus();
        send({ answer: null });
      }
      return;
    }
    const here = e.target.closest?.("[data-index]");
    const act = keyAct(here?.dataset.type ?? "", k);
    if (act?.focus) {
      // Tab: the next or the previous block that takes keys.
      const stops = [...root.querySelectorAll("[data-index][tabindex='0'], [data-index] button[data-button]:not(:disabled), [data-index] select")];
      const i = Math.max(stops.indexOf(e.target), stops.indexOf(here));
      const next = stops[(i + act.focus + stops.length) % stops.length];
      if (next) {
        e.preventDefault();
        e.stopPropagation();
        next.focus();
      }
      return;
    }
    if (e.target.closest?.("input, select, textarea")) return;
    const b = buttonFor(view, k);
    if (b) {
      e.preventDefault();
      e.stopPropagation();
      press(b);
    }
  }

  function answer(i) {
    asked = null;
    pickedIn?.focus();
    send({ answer: i });
  }
</script>

<!-- svelte-ignore a11y_no_noninteractive_element_interactions -->
<div class="blocks block-keys" role="region" aria-label={view?.title || ""} bind:this={root} onkeydown={keydown} onfocusin={offer} onfocusout={leave}>
  {#if view?.stopped}
    <p class="stopped">{t("preview.stopped", { why: view.stopped })}</p>
    <button onclick={() => send("open_again")}>{t("preview.open_again")}</button>
  {:else if view}
    {#if view.title}<h4>{view.title}</h4>{/if}
    <div class="body">
      {#if view.blocks[0]}<Block {view} index={0} {ctx} />{/if}
    </div>
    {#if said || view.status || busy}<p class="status">{said || view.status}{#if busy}<span class="busy">{t("preview.reading")}</span>{/if}</p>{/if}
    {#if asked}
      <div class="ask" role="menu" aria-label={asked.question} style:left="{asked.x}px" style:top="{asked.y}px">
        <p>{asked.question}</p>
        {#each asked.options as o, i (i)}
          {@const s = symbol(o.includes(":") ? o : "")}
          <button role="menuitem" onclick={() => answer(i)}>{#if s.text}<span class={s.cls}>{s.text}</span>{:else}{o}{/if}</button>
        {/each}
      </div>
    {/if}
    {#if link}
      <div class="link-ask" role="dialog" aria-label={t("preview.open_in_browser")}>
        <p>{t("preview.open_in_browser")}</p>
        <p class="address"><bdi>{link}</bdi></p>
        <button class="primary" onclick={() => (invoke("open_path", { path: link }), (link = null))}>{t("action.open")}</button>
        <button onclick={() => (link = null)}>{t("common.cancel")}</button>
      </div>
    {/if}
  {:else}
    <p class="hint">{t("preview.reading")}</p>
  {/if}
</div>

<style>
  .blocks { position: relative; display: flex; flex-direction: column; height: 100%; min-height: 0; box-sizing: border-box; padding: 0.4em; gap: 0.3em; }
  .body { flex: 1; min-height: 0; display: flex; flex-direction: column; }
  h4 { margin: 0; }
  .status { margin: 0; color: var(--hidden-fg); font-size: 0.9em; display: flex; gap: 1em; }
  .busy { font-style: italic; }
  .stopped { color: var(--st-red); }
  .ask, .link-ask { position: absolute; z-index: 5; background: var(--dialog-bg); color: var(--dialog-fg); border: 1px solid var(--border-fg); border-radius: var(--r); box-shadow: var(--shadow); padding: 0.4em; display: flex; flex-wrap: wrap; gap: 0.3em; max-width: 90%; }
  .ask p, .link-ask p { flex-basis: 100%; margin: 0 0 0.2em; }
  .link-ask { left: 1em; top: 2em; }
  .address { font-family: var(--mono-font); word-break: break-all; }
  .piece, .stone { font-size: 1.6em; line-height: 1; }
</style>
