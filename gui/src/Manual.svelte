<script>
  // The full guide, built in (coxswain_core::manual): the docs of this version, in English, read
  // offline. The contents or the search's hits at the side, the page beside them. A link to
  // another page of the guide opens it here; any other link opens the browser, on that click
  // only. Pictures are not built in: each is a link to it on GitHub.
  import { tick } from "svelte";
  import { ui } from "./app.svelte.js";
  import { invoke } from "./lib.js";
  import { t } from "./i18n.svelte.js";
  import { renderMarkdown } from "./renderers.js";

  const m = $derived(ui.modal);
  let contents = $state([]);
  let hits = $state(null);
  let query = $state("");
  let html = $state("");
  let title = $state("");
  let error = $state("");
  let article = $state();
  let field = $state();
  // The page drawn last, so a move to an anchor on it is no new drawing.
  let drawn = "";

  invoke("manual_contents").then((c) => (contents = c), (e) => (error = String(e)));

  const close = () => (ui.modal = m.back ?? null);

  /** Go to `path` at `anchor`; Back returns to where it was. */
  function go(path, anchor = "") {
    m.history = [...(m.history ?? []), { path: m.path, anchor: m.anchor }];
    m.path = path;
    m.anchor = anchor;
  }
  function back() {
    const h = m.history ?? [];
    if (!h.length) return;
    m.history = h.slice(0, -1);
    m.path = h[h.length - 1].path;
    m.anchor = h[h.length - 1].anchor;
  }

  /** GitHub's anchor for a heading's text, as `manual::slug` makes it from the Markdown. */
  const slug = (s) => [...s.toLowerCase()].filter((c) => /[\p{L}\p{N}_ -]/u.test(c)).join("").replaceAll(" ", "-");

  /** The page's HTML with its headings' anchors as GitHub has them (each made from its own
   *  text, a repeated one `-1`, `-2` …), and each picture a link. */
  function prepare(raw) {
    const doc = new DOMParser().parseFromString(raw, "text/html");
    const seen = {};
    for (const h of doc.querySelectorAll("h1, h2, h3, h4, h5, h6")) {
      const s = slug(h.textContent.trim());
      const n = (seen[s] = (seen[s] ?? -1) + 1);
      h.id = n ? `${s}-${n}` : s;
    }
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

  // Draw the page when it changes; then show its anchor.
  $effect(() => {
    const [path, anchor] = [m.path, m.anchor];
    (async () => {
      try {
        if (path !== drawn) {
          const p = await invoke("manual_page", { path });
          const out = prepare(await renderMarkdown(p.text));
          if (m.path !== path) return;
          [html, title, error, drawn] = [out, p.title, "", path];
        }
        await tick();
        show(anchor);
      } catch (e) {
        error = String(e);
      }
    })();
  });

  /** The page at `anchor`, or its top. */
  function show(anchor) {
    const at = anchor && article?.querySelector(`[id="${CSS.escape(anchor)}"], a[name="${CSS.escape(anchor)}"]`);
    if (at) at.scrollIntoView({ block: "start" });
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
      <button disabled={!m.history?.length} title={t("manual.back_tip")} onclick={back}>← {t("manual.back")}</button>
      <button onclick={() => go("docs/README.md")}>{t("manual.contents")}</button>
      <button onclick={close}>{t("common.close")}</button>
    </header>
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
      <article bind:this={article} class="markdown" lang="en" aria-label={title} onclick={click}>
        {#if error}<p class="err">{error}</p>{:else}{@html html}{/if}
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
  .err {
    color: var(--git-conflict-fg);
  }
</style>
