<script>
  // The full guide, built in (coxswain_core::manual): the docs of this version, in English, read
  // offline. The contents or the search's hits at the side, the page beside them. A link to
  // another page of the guide opens it here; any other link opens the browser, on that click
  // only. Pictures are not built in: each is a link to it on GitHub. *Translate this page* has
  // Ask's model put it into the app's language (asked first for a server elsewhere), marked as
  // a machine translation, English a click away.
  import { flushSync, onDestroy, tick } from "svelte";
  import { ui } from "./app.svelte.js";
  import { invoke } from "./lib.js";
  import { t } from "./i18n.svelte.js";
  import { clean, renderMarkdown } from "./renderers.js";
  import { draw, keep, place, sectionOf } from "./manual.js";
  import { Channel } from "@tauri-apps/api/core";

  const m = $derived(ui.modal);
  let contents = $state([]);
  let hits = $state(null);
  let query = $state("");
  // The page shown: its title, its English sections and each of them drawn (`draw`).
  let shown = $state.raw({ path: "", anchor: "", title: "", sections: [], parts: [] });
  let error = $state("");
  let article = $state();
  let field = $state();
  // The page last read, so a translation growing piece by piece does not read it again.
  let page = null;
  // The reader's place as last kept, and where that scrolled to: the same one until they scroll.
  let held = null;
  // Who translates (`manual::Translator`), and why there is none (said once).
  let tr = $state({ who: { kind: "off" }, off: null });
  // The page's translation shown, by section (English where it has not come yet), and whether
  // it is still coming; a server elsewhere waiting for the user's yes.
  let translated = $state.raw(null);
  let translating = $state(false);
  let asking = $state(false);
  let trError = $state("");

  invoke("manual_contents").then((c) => (contents = c), (e) => (error = String(e)));
  invoke("manual_translator").then((x) => (tr = x), () => {});

  // Each translation started; one that ended or was left (English, another page) is not the
  // one shown.
  let run = 0;

  /** Translate the page shown: kept from before, or made now and shown as it comes. `sure`:
   *  the server elsewhere the user said yes to sending it to; another one by now is asked anew. */
  async function translate(sure = null) {
    asking = false;
    trError = "";
    const [path, me] = [m.path, ++run];
    // Who translates now: a model's place can have been learnt since the guide opened.
    tr = await invoke("manual_translator").then((x) => ({ ...x, off: tr.off }), () => tr);
    if (me !== run) return;
    // Kept from before: shown without asking, nothing is sent.
    const kept = await invoke("manual_cached", { path });
    if (me !== run) return;
    if (kept != null) return void (translated = kept);
    if (tr.who.kind === "away" && sure !== tr.who.host) return void (asking = true);
    try {
      const english = (await read(path)).sections.map((s) => s.text);
      if (me !== run) return;
      const on = new Channel();
      on.onmessage = ([i, text]) => me === run && (translated = translated?.map((x, n) => (n === i ? text : x)) ?? null);
      [translating, translated] = [true, english];
      const whole = await invoke("manual_translate", { path, sure, onText: on });
      if (me === run && whole != null) translated = whole;
    } catch (e) {
      if (me === run) [trError, translated] = [String(e), null];
    } finally {
      if (me === run) translating = false;
    }
  }
  // A model whose place is not known yet may go to ollama.com: asked as "may go", not "goes to perhaps".
  const unsure = () => tr.who.host === t("settings.ollama_maybe");

  /** Back to the English page; a translation still coming stops. */
  function english() {
    if (translating) invoke("manual_translate_stop");
    run++;
    [translated, translating, asking, trError] = [null, false, false, ""];
  }

  // Left another way (F1 opens Features over it): the page is no longer sent to the model.
  onDestroy(english);

  /** Close; a translation on its way stops. */
  function close() {
    english();
    ui.modal = m.back ?? null;
  }

  /** Go to `path` at `anchor`; Back returns to where it was. */
  function go(path, anchor = "") {
    if (path !== m.path) english();
    m.history = [...(m.history ?? []), { path: m.path, anchor: m.anchor }];
    m.path = path;
    m.anchor = anchor;
  }
  function back() {
    const h = m.history ?? [];
    if (!h.length) return;
    if (h[h.length - 1].path !== m.path) english();
    m.history = h.slice(0, -1);
    m.path = h[h.length - 1].path;
    m.anchor = h[h.length - 1].anchor;
  }

  /** The page at `path`: its title and its sections, read once. */
  async function read(path) {
    if (page?.path !== path) page = await invoke("manual_page", { path });
    return page;
  }

  /** A section's HTML, each picture a link. No forms: the guide has none, so one is the
   *  translating model's. (Sanitized already, so a diagram keeps its styles.) */
  async function section(text) {
    const doc = new DOMParser().parseFromString(clean(await renderMarkdown(text), { styles: true, forms: false }), "text/html");
    for (const p of doc.querySelectorAll("picture, img")) {
      if (!p.isConnected) continue;
      const img = p.tagName === "IMG" ? p : p.querySelector("img");
      const a = doc.createElement("a");
      a.className = "picture";
      a.setAttribute("href", img?.getAttribute("src") ?? "");
      a.textContent = t("manual.picture", { alt: img?.getAttribute("alt") || basename(img?.getAttribute("src") ?? "") });
      p.replaceWith(a);
    }
    return doc.body.innerHTML;
  }
  const basename = (s) => s.split("/").pop();

  // Draw the page (or its translation, as it grows) when it changes, and show its anchor when
  // that is another one; else the reader stays where they are.
  $effect(() => {
    const [path, anchor, texts] = [m.path, m.anchor ?? "", translated];
    (async () => {
      try {
        const p = await read(path);
        const parts = await draw(shown.path === path ? shown.parts : [], texts ?? p.sections.map((s) => s.text), section);
        if (m.path !== path || translated !== texts) return;
        const moved = shown.path !== path || shown.anchor !== anchor;
        const at = moved || !article ? null : held?.top === article.scrollTop ? held.at : place(article);
        flushSync(() => ([shown, error] = [{ ...p, anchor, parts }, ""]));
        if (!at) return show(anchor);
        keep(article, at);
        held = { at, top: article.scrollTop };
      } catch (e) {
        error = String(e);
      }
    })();
  });

  /** The page at `anchor`, or its top. */
  function show(anchor) {
    held = null;
    const at = anchor && article?.children[sectionOf(shown.sections, anchor)];
    if (at) (at.querySelector(`[id="${CSS.escape(anchor)}"], a[name="${CSS.escape(anchor)}"]`) ?? at).scrollIntoView({ block: "start" });
    else article?.scrollTo({ top: 0 });
  }

  // The hits for what is typed.
  $effect(() => {
    const q = query;
    if (!q.trim()) return void (hits = null);
    invoke("manual_search", { query: q }).then((h) => query === q && (hits = h), () => {});
  });

  /** A click on a link: another page here, or the browser for an address outside the guide. */
  async function click(e) {
    const a = e.target.closest("a");
    if (!a) return;
    e.preventDefault();
    const href = a.getAttribute("href");
    if (!href) return;
    const link = await invoke("manual_follow", { from: m.path, href });
    // The anchor shown already (clicked twice): scrolled to again.
    if (link?.kind === "page" && link.path === m.path && link.anchor === m.anchor) show(link.anchor);
    else if (link?.kind === "page") go(link.path, link.anchor);
    else if (link?.kind === "web")
      invoke("open_path", { path: link.url }).then(
        () => (ui.status = t("features.opening", { url: link.url })),
        (err) => (ui.status = String(err)),
      );
  }

  // Keys from App, through Dialogs: Esc closes (or clears the search), Alt+Left back, the
  // arrows and pages scroll the page.
  ui.modal.key = (k) => {
    const by = { Up: -40, Down: 40, PageUp: -400, PageDown: 400 }[k];
    if (k === "Esc") {
      if (query) query = "";
      else if (translating || asking) english();
      else close();
    } else if (k === "Alt+Left") back();
    else if (by) article?.scrollBy({ top: by });
    else return false;
    return true;
  };
  tick().then(() => field?.focus());
</script>

<div class="backdrop" role="presentation" onclick={(e) => e.target === e.currentTarget && close()}>
  <div class="manual" role="dialog" aria-modal="true" aria-label={t("manual.title")}>
    <header>
      <h2>{t("manual.title")}</h2>
      <span class="note">{t("manual.english")}</span>
      <span class="grow"></span>
      {#if tr.who.kind !== "off" && translated == null && !asking}
        <button title={tr.who.kind === "away" ? t(unsure() ? "manual.translate_maybe_tip" : "manual.translate_away_tip", { host: tr.who.host }) : t("manual.translate_tip", { model: tr.who.model })} onclick={() => translate()}>{t("manual.translate")}</button>
      {/if}
      <button disabled={!m.history?.length} title={t("manual.back_tip")} onclick={back}>← {t("manual.back")}</button>
      <button onclick={() => go("docs/README.md")}>{t("manual.contents")}</button>
      <button onclick={close}>{t("common.close")}</button>
    </header>
    {#if tr.off}<p class="note">{tr.off}</p>{/if}
    {#if asking}
      <p class="ask">{t(unsure() ? "manual.translate_maybe" : "manual.translate_away", { host: tr.who.host })} <button class="primary" onclick={() => translate(tr.who.host)}>{t("manual.send")}</button> <button onclick={english}>{t("common.cancel")}</button></p>
    {/if}
    {#if translated != null}
      <p class="machine">{translating ? t("manual.translating", { model: tr.who.model }) : t("manual.machine", { model: tr.who.model })} <button onclick={english}>{t("manual.show_english")}</button></p>
    {/if}
    {#if trError}<p class="err">{trError}</p>{/if}
    <div class="body">
      <nav>
        <input bind:this={field} bind:value={query} placeholder={t("manual.search")} spellcheck="false" aria-label={t("manual.search")} />
        <ul>
          {#if hits}
            {#each hits as h, i (i)}
              <li><button class:on={h.path === m.path} onclick={() => go(h.path, h.anchor)}><b>{h.title}</b> {h.text}</button></li>
            {:else}
              <li class="none">{t("manual.none")}</li>
            {/each}
          {:else}
            {#each contents as p (p.path)}
              <li><button class:on={p.path === m.path} onclick={() => go(p.path)}>{p.title}</button></li>
            {/each}
          {/if}
        </ul>
      </nav>
      <!-- svelte-ignore a11y_click_events_have_key_events, a11y_no_noninteractive_element_interactions -->
      <article bind:this={article} class="markdown" lang="en" aria-label={shown.title} onclick={click}>
        {#if error}<p class="err">{error}</p>{:else}
          {#each shown.parts as p, i (i)}
            <section lang={p.text === shown.sections[i].text ? "en" : ui.cfg.language}>{@html p.html}</section>
          {/each}
        {/if}
      </article>
    </div>
    <p class="keys">{t("manual.keys")}</p>
  </div>
</div>

<style>
  .backdrop {
    position: fixed;
    inset: 0;
    display: grid;
    place-items: center;
    background: rgb(0 0 0 / 0.45);
    z-index: 10;
  }
  .manual {
    width: min(1200px, 95vw);
    height: 90vh;
    display: flex;
    flex-direction: column;
    gap: 8px;
    padding: 12px 16px;
    background: var(--dialog-bg);
    color: var(--dialog-fg);
    border: 1px solid var(--border-fg);
    border-radius: var(--r-lg);
    box-shadow: var(--shadow);
    box-sizing: border-box;
  }
  header {
    display: flex;
    align-items: center;
    gap: 8px;
  }
  h2 {
    margin: 0;
    font-size: 1.1em;
  }
  .note,
  .keys,
  .none {
    color: var(--hidden-fg);
  }
  .grow {
    flex: 1;
  }
  .body {
    flex: 1;
    min-height: 0;
    display: grid;
    grid-template-columns: minmax(200px, 28%) 1fr;
    gap: 12px;
  }
  nav {
    display: flex;
    flex-direction: column;
    gap: 6px;
    min-height: 0;
  }
  nav ul {
    list-style: none;
    margin: 0;
    padding: 0;
    overflow: auto;
  }
  nav li button {
    display: block;
    width: 100%;
    text-align: start;
    border: none;
    background: none;
    padding: 3px 6px;
    color: inherit;
    font: inherit;
    border-radius: var(--r);
  }
  nav li button.on {
    background: var(--cursor-bg);
    color: var(--cursor-fg);
  }
  article {
    overflow: auto;
    padding: 0 8px;
    line-height: 1.5;
    user-select: text;
    /* The place is kept by `keep`, the same in every web view. */
    overflow-anchor: none;
    /* What a translating model styles as position: fixed stays inside the page. */
    contain: paint;
  }
  article :global(pre),
  article :global(code) {
    font-family: var(--mono-font), var(--scripts);
  }
  article :global(pre) {
    overflow: auto;
    padding: 6px 8px;
    border: 1px solid var(--border-fg);
    border-radius: var(--r);
  }
  article :global(a) {
    color: var(--directory-fg);
  }
  article :global(a.picture) {
    font-style: italic;
  }
  article :global(table) {
    border-collapse: collapse;
  }
  article :global(td),
  article :global(th) {
    border: 1px solid var(--border-fg);
    padding: 3px 6px;
  }
  .keys {
    margin: 0;
    font-size: 0.9em;
  }
  .machine,
  .ask {
    margin: 0;
    padding: 4px 8px;
    border: 1px dashed var(--border-fg);
    border-radius: var(--r);
  }
  .err {
    color: var(--git-conflict-fg);
  }
</style>
