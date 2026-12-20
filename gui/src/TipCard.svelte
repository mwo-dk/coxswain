<script>
  // A feature tip (`coxswain_core::tips`): one now and then, when the user has been idle, never
  // over a dialog. Read more opens F1 → Features at it; the two buttons silence this tip or all.
  import { onMount } from "svelte";
  import { ui } from "./app.svelte.js";
  import { invoke } from "./lib.js";
  import { t } from "./i18n.svelte.js";

  const IDLE_MS = 20000;
  let tip = $state(null);
  let last = Date.now();

  onMount(() => {
    const seen = () => (last = Date.now());
    addEventListener("keydown", seen, true);
    addEventListener("pointerdown", seen, true);
    addEventListener("pointermove", seen, true);
    const timer = setInterval(async () => {
      if (tip || ui.cfg.pick || ui.modal || ui.status || ui.cmd || ui.quick !== null || !document.hasFocus() || Date.now() - last < IDLE_MS) return;
      try {
        const next = await invoke("tip_next");
        if (next && !ui.modal) tip = next;
      } catch {}
    }, 5000);
    return () => {
      clearInterval(timer);
      removeEventListener("keydown", seen, true);
      removeEventListener("pointerdown", seen, true);
      removeEventListener("pointermove", seen, true);
    };
  });

  const close = () => (tip = null);
  const more = () => {
    ui.modal = { kind: "help", tab: "features", filter: tip.title };
    close();
  };
  const dont = () => invoke("dismiss_notice", { id: tip.id }).then(close, close);
  const none = () => invoke("tips_off").then(close, close);
</script>

{#if tip}
  <aside class="tip" role="status">
    <button class="x" onclick={close} title={t("common.close")} aria-label={t("common.close")}>×</button>
    <strong>{tip.title}</strong>
    <p>{tip.what}</p>
    {#if tip.keys}<p class="hint">{t("features.tab_keys")}: {tip.keys}</p>{/if}
    <div class="buttons">
      <button onclick={more}>{t("features.read_more")}</button>
      <button onclick={dont}>{t("tip.silence")}</button>
      <button onclick={none}>{t("tip.none")}</button>
    </div>
  </aside>
{/if}

<style>
  .tip {
    position: fixed;
    right: 16px;
    bottom: 40px;
    max-width: 360px;
    padding: 10px 14px;
    background: var(--sidebar-bg, #18191b);
    color: var(--panel-fg, #ddd);
    border: 1px solid var(--accent-bg, #888);
    border-radius: var(--r, 6px);
    z-index: 50;
  }
  p {
    margin: 4px 0;
  }
  .hint {
    opacity: 0.7;
  }
  .buttons {
    display: flex;
    flex-wrap: wrap;
    gap: 6px;
    margin-top: 6px;
  }
  .x {
    float: right;
    background: none;
    border: none;
    color: inherit;
    cursor: pointer;
  }
</style>
