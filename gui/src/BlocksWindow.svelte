<script>
  // A preview in blocks in a window of its own (the BOM's and provenance's ⤢): its own session
  // on the file, through the one door, closed with the window.
  import { invoke, basename } from "./lib.js";
  import { ui, otherTab } from "./app.svelte.js";
  import { t } from "./i18n.svelte.js";
  import Blocks from "./Blocks.svelte";

  let { path, kind } = $props();
  let opened = $state(null);
  let error = $state("");
  $effect(() => {
    let gone = false;
    const beside = ui.dual ? (otherTab()?.dir ?? null) : null;
    invoke("preview_open", { path, kind, width: Math.round(innerWidth * 0.9), height: Math.round(innerHeight * 0.9), beside }).then(
      (o) => (gone ? o.id && invoke("preview_close", { id: o.id }) : o.arm === "legacy" ? (ui.modal = null) : (opened = { path, kind, ...o })),
      (e) => (error = String(e)),
    );
    return () => (gone = true);
  });
</script>

<div class="window" role="dialog" aria-modal="true" aria-label={basename(path)}>
  <header class="top">
    <h2>{basename(path)}</h2>
    <button class="x" title={t("common.close")} onclick={() => (ui.modal = null)}>×</button>
  </header>
  <div class="body">
    {#if error}<p class="note">{error}</p>{:else if opened}{#key opened.id}<Blocks {opened} />{/key}{/if}
  </div>
</div>

<style>
  .window {
    position: fixed;
    inset: 4vh 4vw;
    z-index: 11;
    display: flex;
    flex-direction: column;
    background: var(--dialog-bg);
    color: var(--dialog-fg);
    border: 1px solid var(--border-fg);
    border-radius: var(--r-lg);
    box-shadow: var(--shadow);
  }
  .top {
    display: flex;
    align-items: center;
    padding: 10px 16px;
    border-bottom: 1px solid var(--border-fg);
  }
  .top h2 { flex: 1; margin: 0; font-size: 1em; }
  .body { flex: 1; min-height: 0; overflow: hidden; padding: 0 16px 8px; display: flex; flex-direction: column; }
</style>
