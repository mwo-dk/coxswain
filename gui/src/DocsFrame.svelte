<script>
  // A preview session's `web` block (#1357): the documents' viewer (gui/sealed/docs) in the sealed
  // web view, opened over what the block serves (`preview_web`). The frame asks this page for what
  // it cannot reach itself, by message (see the top of gui/sealed/docs/docs.js): the theme and the
  // words, files beside the document (only from its folder, `sealed_beside`), the session (an
  // AsciiDoc document's diagrams), and a web address the user clicked, which Blocks asks about
  // before anything opens. Nothing else it says is acted on; its error text is cut short.
  import { invoke } from "./lib.js";
  import { t } from "./i18n.svelte.js";
  import SealedFrame from "./SealedFrame.svelte";
  import { fromFrame } from "./frame-keys.js";

  /** `id`: the preview session; `block`: its `web` block; `ctx`: Blocks.svelte's (follow, say). */
  let { id, block, ctx, title = "" } = $props();
  let token = $state(null);
  let shown = $state(false);
  /** An HTML page (`docs/index.html#html`), not a document the viewer draws in the theme. */
  const isPage = $derived(/#html$/.test(block?.entry ?? ""));
  let box = $state();

  /** The theme's colours and fonts the viewer draws with, as this page has them now. */
  const VARS = ["--preview-bg", "--preview-fg", "--font-size", "--panel-bg", "--panel-fg", "--status-bg", "--border-fg", "--font", "--mono-font", "--scripts", "--dialog-input-bg", "--accent-bg", "--r", "--r-sm", "--hidden-fg", "--git-added-fg", "--git-deleted-fg", "--git-modified-fg", "--git-renamed-fg", "--symlink-fg", "--search-hit-fg", "--directory-fg"];
  function theme() {
    const css = getComputedStyle(document.documentElement);
    return { theme: Object.fromEntries(VARS.map((v) => [v, css.getPropertyValue(v).trim()])), dark: css.colorScheme.includes("dark") };
  }

  function onmessage(m, reply) {
    if (!m.docs) return;
    const answer = (p) => p.then((r) => reply({ id: m.id, ...r }), (err) => reply({ id: m.id, error: String(err?.message ?? err).slice(0, 300) }));
    if (m.ready) reply({ ...theme(), texts: { reading: t("preview.reading"), too_large: t("render.too_large"), too_long: t("oserr.timed_out"), not_built: t("modules.not_built") } });
    else if (typeof m.fetch === "string" && Number.isInteger(m.id)) answer(invoke("sealed_beside", { token, name: m.fetch }).then((file) => ({ file })));
    else if (m.session && typeof m.session === "object" && Number.isInteger(m.id))
      answer(invoke("preview_event", { id, event: { message: JSON.stringify(m.session) } }).then((r) => ({ reply: r.next === "reply" ? JSON.parse(r.text) : null })));
    else if (typeof m.link === "string" && /^(https?|mailto):/i.test(m.link)) ctx.follow(m.link.slice(0, 2048));
    else if (m.shown) shown = true;
    else if (m.key) pressed(fromFrame(m.key));
    else if (typeof m.error === "string") ctx.say(m.error.slice(0, 300));
  }

  /** One of the app's keys, pressed in the frame (#1570): Esc gives the keys back to the panels,
   *  as it does from any part of a preview; the others are pressed here, where the frame sits, so
   *  the preview's buttons and the app have them as from any other part. */
  function pressed(init) {
    if (!init) return;
    if (init.key === "Escape") {
      // Blurring the frame itself leaves it the keys in WebKit: the focus comes out to the box
      // first, then goes.
      box?.focus();
      box?.blur();
    } else box?.dispatchEvent(new KeyboardEvent("keydown", init));
  }
</script>

<!-- A web page is drawn on white whatever the theme, as a browser draws one with no background
     of its own; its frame is light too, so a page that asks for a dark scheme gets its own dark
     page, painted by the frame. -->
<div class="docs" class:page={isPage} data-shown={shown || undefined} bind:this={box} tabindex="-1">
  <SealedFrame open={() => invoke("preview_web", { id, block: block.id })} light={isPage} {title} {onmessage} failed={(e) => ctx.say(e)} bind:token />
</div>

<style>
  .docs {
    flex: 1;
    min-height: 12em;
    display: flex;
    flex-direction: column;
    border: 1px solid var(--border-fg);
    border-radius: var(--r-sm);
    overflow: hidden;
  }
  .docs:focus {
    outline: none;
  }
  .docs.page {
    background: #fff;
  }
  .docs :global(iframe) {
    flex: 1;
    height: auto;
  }
</style>
