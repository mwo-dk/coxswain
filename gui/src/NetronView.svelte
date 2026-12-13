<script>
  // A neural network model's graph (docs/previews/neural-networks.md), drawn by Netron
  // (gui/public/vendor/netron, made by gui/netron/build.mjs) in a sealed web view: the model is
  // file 0 of its session, which Netron's frame reads itself; a file it names next to the model
  // (weights, external data) is added to the session here, only from the model's own folder
  // (`sealed_beside`). Nothing comes back but "drawn" or an error: no link it asks for is opened,
  // so nothing it was handed can leave the machine.
  import { basename, invoke } from "./lib.js";
  import { t } from "./i18n.svelte.js";
  import SealedFrame from "./SealedFrame.svelte";

  /** `dir`: a Core ML package, a folder: Netron opens its Manifest.json. */
  let { path, dir = false } = $props();

  let error = $state("");
  let shown = $state(false);
  let token = $state(null);

  const main = $derived(dir ? "Manifest.json" : basename(path));
  // The frame's own words, cut short: it cannot fill the app's page with text of its choosing.
  const failed = (e) => (error = e === "too_large" ? t("render.too_large") : String(e).slice(0, 300));

  function onmessage(m, reply) {
    if (!m.netron) return;
    if (m.ready) reply({ open: main, file: 0 });
    else if (m.shown) shown = true;
    else if (typeof m.error === "string") failed(m.error);
    else if (typeof m.fetch === "string" && Number.isInteger(m.id))
      invoke("sealed_beside", { token, name: m.fetch }).then(
        (file) => reply({ id: m.id, file }),
        (err) => reply({ id: m.id, error: String(err?.message ?? err) }),
      );
  }
</script>

{#if error}
  <p class="more">{t("netron.failed")} {error}</p>
{/if}
<div class="netron" class:hidden={!!error} data-shown={shown || undefined}>
  <SealedFrame viewer="netron" {path} {dir} title={t("netron.title", { name: basename(path) })} {onmessage} {failed} bind:token />
  {#if !shown && !error}<p class="more">{t("netron.reading")}</p>{/if}
</div>
<p class="credit">{t("netron.credit")}</p>

<style>
  .netron {
    position: relative;
    height: 48vh;
    min-height: 280px;
    border: 1px solid var(--border-fg);
    border-radius: var(--r-sm);
    overflow: hidden;
  }
  .netron.hidden {
    display: none;
  }
  .netron .more {
    position: absolute;
    left: 10px;
    top: 6px;
    margin: 0;
  }
  .credit {
    font-size: 0.85em;
    opacity: 0.75;
    margin: 4px 0 0;
  }
</style>
