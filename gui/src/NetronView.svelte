<script>
  // A neural network model's graph (docs/previews/neural-networks.md), drawn by Netron
  // (gui/public/vendor/netron, made by gui/netron/build.mjs) in the sealed web view of the model's
  // preview session (`preview::Models`, its `web` view): the model is the first file it serves,
  // which Netron's frame reads itself; a file it names next to the model
  // (weights, external data) is added to the session here, only from the model's own folder
  // (`sealed_beside`). Nothing comes back but "drawn" or an error: no link it asks for is opened,
  // so nothing it was handed can leave the machine.
  import { invoke } from "./lib.js";
  import { t } from "./i18n.svelte.js";
  import SealedFrame from "./SealedFrame.svelte";

  /** `opened`: the session's sealed view, `{ token, url }`; `name`: the model's file name;
   *  `dir`: a Core ML package, a folder: Netron opens its Manifest.json. */
  let { opened, name, dir = false } = $props();

  let error = $state("");
  let shown = $state(false);
  let token = $state(null);

  const main = $derived(dir ? "Manifest.json" : name);
  // The session's web view did not open (a package without its Manifest.json): why.
  $effect(() => {
    if (opened?.error) failed(opened.error);
  });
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
  {#if !opened?.error}<SealedFrame trusted {opened} title={t("netron.title", { name })} {onmessage} {failed} bind:token />{/if}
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
