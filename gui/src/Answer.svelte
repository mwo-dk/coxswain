<script>
  // An answer of Ask: the blocks the core read from it (coxswain_core::answer). What the model
  // wrote becomes text here, never HTML; only a formula is HTML, KaTeX's own, sanitized
  // (`formulas`). Nothing in an answer loads: a picture came as a link to it.
  import { formulas } from "./renderers.js";

  let { blocks, sources, typing = false, at = null, onsource, onlink } = $props();

  // KaTeX, loaded for the first formula; its source shows until then.
  let draw = $state.raw(null);
  const load = () => void formulas().then((f) => (draw = f), () => {});

  /** The marked part of an answer, each formula as its LaTeX. */
  function oncopy(ev) {
    const sel = getSelection();
    if (!sel?.rangeCount || sel.isCollapsed) return;
    const range = sel.getRangeAt(0).cloneRange();
    const formula = (n) => (n.nodeType === 1 ? n : n.parentElement)?.closest("[data-tex]");
    const [a, b] = [formula(range.startContainer), formula(range.endContainer)];
    if (a) range.setStartBefore(a);
    if (b) range.setEndAfter(b);
    const box = document.createElement("div");
    box.style.cssText = "position: fixed; left: -99999px; white-space: pre-wrap";
    box.append(range.cloneContents());
    for (const f of box.querySelectorAll("[data-tex]")) f.replaceWith(f.getAttribute("data-tex"));
    document.body.append(box);
    ev.clipboardData.setData("text/plain", box.innerText);
    box.remove();
    ev.preventDefault();
  }
</script>

{#snippet formula(s)}
  {@const display = s.k === "display"}
  {@const html = draw?.(s.text, display)}
  {@const mark = display ? "$$" : "$"}
  <span class={display ? "display" : "math"} data-tex={mark + s.text + mark} {@attach load}>{#if html}{@html html}{:else}<code>{s.text}</code>{/if}</span>
{/snippet}

{#snippet words(s)}{#if s.k === "break"}<br />{:else if s.k === "code"}<code>{s.text}</code>{:else if s.k === "math" || s.k === "display"}{@render formula(s)}{:else if s.k === "cite"}[{s.text}]{:else}{s.text}{/if}{/snippet}

{#snippet line(spans)}{#each spans as s, i (i)}<span class:b={s.bold} class:i={s.italic} class:s={s.strike}>{#if s.href}<button class="to" class:cursor={s.href === at} title={s.href} onclick={() => onlink(s.href)}>{@render words(s)}</button>{:else if s.k === "cite" && sources[s.text - 1]}<button class="cite" title={sources[s.text - 1]} onclick={() => onsource(s.text - 1)}>[{s.text}]</button>{:else}{@render words(s)}{/if}</span>{/each}{/snippet}

{#snippet all(list)}
  {#each list as b, i (i)}
    {#if b.k === "para"}<p dir="auto">{@render line(b.spans)}</p>
    {:else if b.k === "head"}<p class="head" role="heading" aria-level={Math.min(6, b.level + 2)} dir="auto">{@render line(b.spans)}</p>
    {:else if b.k === "code"}<pre dir="ltr"><code>{b.text}</code></pre>
    {:else if b.k === "quote"}<blockquote>{@render all(b.blocks)}</blockquote>
    {:else if b.k === "rule"}<hr />
    {:else if b.k === "table"}
      <div class="wide"><table>
        <tbody>{#each b.rows as r, j (j)}<tr>{#each r as c, n (n)}{#if j === 0}<th dir="auto">{@render line(c)}</th>{:else}<td dir="auto">{@render line(c)}</td>{/if}{/each}</tr>{/each}</tbody>
      </table></div>
    {:else if b.start == null}<ul>{#each b.items as it, j (j)}<li dir="auto">{@render all(it)}</li>{/each}</ul>
    {:else}<ol start={b.start}>{#each b.items as it, j (j)}<li dir="auto">{@render all(it)}</li>{/each}</ol>{/if}
  {/each}
{/snippet}

<!-- svelte-ignore a11y_no_static_element_interactions -->
<div class="answer" class:typing {oncopy}>
  {@render all(blocks)}
  {#if typing && blocks.at(-1)?.k !== "para"}<p></p>{/if}
</div>

<style>
  /* A formula may ask for any place: it paints nothing outside its answer. */
  .answer { contain: paint; margin: 0 0 0.4em; line-height: 1.45; user-select: text; -webkit-user-select: text; overflow-wrap: anywhere; }
  p, ul, ol, pre, blockquote, .wide { margin: 0 0 0.5em; }
  p { white-space: pre-wrap; }
  li p { margin: 0 0 0.15em; }
  ul, ol { padding-inline-start: 2em; }
  .head, .b { font-weight: bold; }
  .i { font-style: italic; }
  .s { text-decoration: line-through; }
  code { font-family: var(--mono-font), var(--scripts); font-size: 0.95em; color: var(--executable-fg, inherit); }
  pre { overflow-x: auto; padding: 6px 8px; border: 1px solid color-mix(in srgb, currentColor 30%, transparent); border-radius: var(--r); overflow-wrap: normal; }
  blockquote { border-inline-start: 3px solid color-mix(in srgb, currentColor 30%, transparent); padding-inline-start: 0.8em; }
  .wide { overflow-x: auto; }
  table { border-collapse: collapse; overflow-wrap: normal; }
  th, td { border: 1px solid color-mix(in srgb, currentColor 30%, transparent); padding: 2px 8px; text-align: start; }
  /* What a formula moves out of its place (`\hspace{-9em}`) covers no other text. */
  .math { display: inline-block; white-space: nowrap; clip-path: inset(-0.15em); }
  /* Its source instead wraps as text does. */
  .math:has(> code) { display: inline; white-space: normal; clip-path: none; }
  .display { display: block; overflow-x: auto; overflow-y: hidden; padding: 0.2em 0; }
  /* The line after one begins by itself. */
  span:has(> .display) + span > br { display: none; }
  .display :global(.katex-display) { margin: 0.2em 0; }
  .cite, .to { all: unset; cursor: pointer; color: var(--accent, currentColor); text-decoration: underline; }
  .cite:focus-visible, .to:focus-visible { outline: 1px solid currentColor; }
  .to.cursor { outline: 1px solid currentColor; outline-offset: 1px; }
  .typing > p:last-child::after { content: "▍"; animation: blink 1s steps(2) infinite; }
  @keyframes blink { to { opacity: 0; } }
</style>
