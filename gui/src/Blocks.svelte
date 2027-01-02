<script>
  // A preview drawn in blocks (`coxswain_core::preview`, gui/src-tauri/src/blocks.rs): one
  // session for the file shown, its view drawn by Block.svelte, events sent as the user picks,
  // presses and steps, and large blocks fetched only where they are on screen. Its keys come
  // from coxswain-core (`preview_keys`), the same as in the terminal app; its buttons are also in
  // the action menu (Shift+F10), F9 and F1 while it has the focus. Everything a view holds may
  // come from a plugin: it is drawn as text, never as HTML.
  import { onDestroy, tick, untrack } from "svelte";
  import { invoke, webLink, keyString, keysToBoard, keyShown } from "./lib.js";
  import { ui, tab, item, otherTab, showInTab, focusPane, refreshUndo, reloadAll, convertEbook, makeExport, pageScripts } from "./app.svelte.js";
  import { t } from "./i18n.svelte.js";
  import { buttonFor, buttonsOf, isWeb, symbol, store, boardOf, around, dropTiles, wakes, serial, keysFree } from "./blocks.js";
  import Block from "./Block.svelte";

  /** `opened`: what `preview_open` answered for this file (the door, Preview.svelte, opens it
   *  and hands it here). `web`: the sealed web view's snippet (#1348), given a `web` block. */
  /** `onlocked(path)`: the file is read out of an archive that wants a password. */
  /** `grab`: the view takes the keys when it opens (a window of its own: Open games). */
  /** `title`: the file's name, which a proposed change's question names for a built-in preview. */
  let { opened, web = null, onlocked = null, grab = false, title = "" } = $props();
  let grabbed = false;

  let view = $state.raw(null);
  /** Parts that are only as high as they draw (a picture, a player, a note, facts, buttons; not
   *  a document's PDF): the view is too, with no room to fill below them. */
  const FIT = ["split", "picture", "media", "fields", "note", "buttons", "choice"];
  const fit = $derived(!!view?.blocks?.length && view.blocks.every((x) => FIT.includes(x?.type) && !(x.type === "media" && x.mime === "application/pdf")));
  let busy = $state(false);
  /** The question's menu, at the thing picked: { options, x, y }. */
  let asked = $state(null);
  /** A web or mail address a link asks to open (`webLink`), shown whole first. While it shows it
   *  has the keys: Tab between Open and Cancel, Enter on the one focused, Esc cancels (#1463). */
  let link = $state(null);
  /** What had the focus when the link asked: it gets it back once the question is answered. */
  let linkFrom = null;
  /** Enter opens only once a key was let go (or a moment) after the box showed: the Enter that
   *  asked, held or pressed twice fast, never opens an address unread. */
  let linkArmed = false;
  let armWait;
  function askLink(l) {
    linkFrom = document.activeElement;
    link = l;
    linkArmed = false;
    clearTimeout(armWait);
    armWait = setTimeout(() => (linkArmed = true), 400);
    // The keys come to the box only when the preview has them: a link a document's frame
    // asks about never takes the focus from where the user is typing.
    if (root?.contains(document.activeElement)) tick().then(() => root?.querySelector(".link-ask[role=dialog] .primary")?.focus());
  }
  onDestroy(() => clearTimeout(armWait));
  let linksAsked = 0;
  function linkDone(open) {
    if (open && link) invoke("open_path", { path: link.href });
    link = null;
    if (root?.contains(linkFrom)) linkFrom.focus();
    else root?.querySelector("[data-index][tabindex='0']")?.focus();
  }
  let said = $state("");
  /** The session asked for a second file: its prompt, and the path typed (the file under the
   *  other pane's cursor to start with). */
  let picking = $state(null);
  /** A proposed change is shown in Compare: no ticks meanwhile. */
  let proposing = false;
  /** Where the keys were before it. */
  let proposedFrom = null;
  let root = $state();
  let lastPick = null;
  /** The part a pick came from: it gets the focus back once the question is answered. */
  let pickedIn = null;
  let gone = false;
  /** Events go to the session one after another, so each answer (the newest view, a proposal,
   *  a file to pick) comes back in order and none is dropped (#1454). */
  const inOrder = serial();
  /** A session stopped while idle answers ticks with `asleep`: no more ticks until the user acts. */
  let asleep = $state(false);
  /** When the user last did something in the preview (a pointer pressed, a key), 0 once a redraw
   *  woke the session for it: only right after may a redraw that found it stopped wake it, so a
   *  view that redraws by itself never undoes the idle stop (`wakes`). */
  let gesture = 0;
  /** Fetched parts of large blocks, by id, for one revision at a time (`blocks.js` `store`). */
  const stores = new Map();
  let storesGen = 0;
  const drop = (s) => {
    s.dropped = true;
    if (s.url) URL.revokeObjectURL(s.url);
    dropTiles(s, new Set(), (u) => URL.revokeObjectURL(u));
  };
  const dropAll = () => {
    for (const s of stores.values()) drop(s);
    stores.clear();
  };
  /** At most this many fetches wait on the session at once; the rest queue here. */
  const IN_FLIGHT = 4;
  let flying = 0;
  const queue = [];
  const next = () => {
    // The newest first: while a scrollbar is dragged, the rows on screen now come before those
    // it passed.
    while (flying < IN_FLIGHT && queue.length) queue.pop()();
  };

  const ctx = {
    get id() { return opened.id; },
    get web() { return web; },
    /** Coxswain's own preview, not a plugin's: its tabs open where the user last chose. */
    get builtIn() { return !opened.plugin; },
    /** The view is as high as what it shows (`fit`). */
    get fit() { return fit; },
    /** The whole view: its buttons have keys, whichever block has the focus. */
    get view() { return view; },
    /** The store of block `id` at `revision`: kept while that revision lasts; another revision
     *  or generation drops it (and its blob). */
    store(id, revision) {
      const gen = view?.generation ?? 0;
      if (gen !== storesGen) {
        dropAll();
        storesGen = gen;
      }
      let s = stores.get(id);
      if (s && s.revision !== revision) {
        drop(s);
        s = null;
      }
      if (!s) stores.set(id, (s = { ...store(), revision }));
      return s;
    },
    /** `redraw`: no user asked (a count grew): it keeps no session alive. `live`: whether it is
     *  still wanted when its turn comes; one that is not (scrolled away, its block gone) is
     *  never asked, and comes back `false` (#1823). */
    fetch(block, revision, want, redraw = false, live = () => true) {
      const since = Date.now() - gesture;
      return new Promise((done) => {
        queue.push(() => {
          if (gone || !live()) return done(false);
          flying++;
          invoke("preview_fetch", { id: opened.id, block, revision, want, redraw })
            .then(done, (e) => {
              // A redraw a session stopped while idle refused (a tab shown, a pane resized: the
              // user's doing, with no event): asked again as the user's, which wakes it.
              if (gesture && wakes(redraw, e, since)) {
                gesture = 0;
                return ctx.fetch(block, revision, want, false, live).then(done);
              }
              // A stale block or a stopped session: take the view again (it says why).
              if (String(e) === "stale" || String(e) === "stopped") send("view");
              else said = String(e);
              done(null);
            })
            .finally(() => {
              flying--;
              next();
            });
        });
        next();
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
    async follow(l) {
      const asked = ++linksAsked;
      // A link that cannot be shown safely (a user name before the host, too long) is refused, and says so.
      if (isWeb(l)) {
        const w = await webLink(l).catch(() => null);
        // A later link, or the preview gone, while core was asked: drop this one.
        if (gone || asked !== linksAsked) return;
        if (w) askLink(w);
        else said = t("preview.link_refused");
      }
      else send({ follow: l });
    },
  };

  async function send(event) {
    if (gone) return;
    // A button the app runs itself (core's `preview::AppAction`): the session hears nothing.
    const id = event?.press?.[0];
    if (typeof id === "string" && id.startsWith("app:")) return appAction(id.slice(4));

    if (event !== "tick") asleep = false;
    let r;
    try {
      r = await inOrder(() => invoke("preview_event", { id: opened.id, event, other: otherFile() }));
    } catch (e) {
      said = String(e);
      return;
    }
    if (!gone) took(r);
    return r;
  }

  /** The file under the other pane's cursor: what a file a session asks for starts as (core
   *  decides, `preview::control`). */
  const otherFile = () => {
    const it = ui.dual ? item(otherTab()) : null;
    return it && !it.is_dir ? it.path : null;
  };

  /** A panel clicked while an answer was on its way keeps the keys. */
  const free = () => keysFree(document.activeElement, document.body, root);

  /** Does what an answer says (`next`), and says its line. */
  function took(r) {
    if (r.asleep) asleep = true;
    // A plugin that switched its kind of view: its sealed web view opened anew, or closed (#1434).
    if ("web" in r) opened.web = r.web;
    if (r.next === "view") show(r.view);
    else if (r.next === "propose") propose(r);
    else if (r.next === "show") show_in_pane(r.path, r.dir);
    else if (r.next === "pick_file") {
      picking = { prompt: r.prompt, value: r.start };
      if (free()) tick().then(() => root?.querySelector(".pick-file input")?.focus());
    }
    // Another file's preview at a place in it (a game Find this position found there): in a
    // window of its own.
    else if (r.next === "open") ui.modal = { kind: "blocks", path: r.path, state: r.state, any: opened.kind, feature: ui.modal?.feature ?? "chess" };
    if (r.said) said = r.said;
  }

  /** A file or folder the session names, in a pane: the other pane (so the preview stays), else
   *  this one; in a window, the window closes first. */
  async function show_in_pane(path, dir) {
    let tb = tab();
    if (ui.modal?.kind === "blocks") ui.modal = null;
    else if (ui.dual) {
      tb = otherTab();
      focusPane(ui.activePane ^ 1);
    }
    await showInTab(tb, path, dir);
    ui.status = t("status.showing", { name: path.split(/[\\/]/).pop() });
  }

  /** The file picked for the session, or none when cancelled: the keys go back to the preview. A
   *  path that is no file is said, and the line stays to be put right. */
  async function pickDone(path) {
    const was = picking;
    const here = root?.contains(document.activeElement);
    picking = null;
    const typed = path?.trim() || null;
    const r = await send({ picked: typed });
    if (typed && !r && !gone && !picking) {
      picking = was;
      if (free()) tick().then(() => root?.querySelector(".pick-file input")?.focus());
    } else if (here && free() && !gone && !picking && ["view", "same"].includes(r?.next)) {
      tick().then(() => root?.querySelector("[data-index][tabindex='0']")?.focus());
    }
  }

  /** A proposed change, kept aside by the app: its difference in Compare, read only, until the
   *  user saves or discards it there (`preview_decide`). */
  function propose(r) {
    proposing = true;
    // The keys go to Compare, which reads them at the window: not to the block left behind it.
    proposedFrom = document.activeElement;
    if (root?.contains(proposedFrom)) proposedFrom.blur();
    const who = opened.plugin ?? title;
    ui.modal = {
      kind: "compare",
      feature: "proposed_edits",
      left: r.old,
      right: r.new,
      proposal: {
        id: opened.id,
        nonce: r.nonce,
        archived: r.archived ?? null,
        ask: t("propose.ask", { who, summary: r.summary }),
        name: r.new_file ? `${r.name} ${t("propose.new_side")}` : `${r.name} ✎`,
        done: decided,
      },
      // From a games window: back to it after Save or Discard; it stays open meanwhile.
      back: ui.modal?.kind === "blocks" ? ui.modal : null,
    };
  }

  /** What Save or Discard left: the session's next view, the line said, Undo and the panes read again. */
  async function decided(r) {
    proposing = false;
    if (gone) return;
    said = "";
    took(r);
    if (r.undo) {
      await refreshUndo(r.said);
      said = ui.status;
      reloadAll();
    }
    if (root?.contains(proposedFrom)) proposedFrom.focus();
  }

  /** `settings:<section>` opens Settings there; `copy:<text>` puts the text on the clipboard;
   *  `convert_ebook` and `adoc_pdf` ask Convert e-book's or Build PDF's question for the file shown;
   *  `page_scripts` runs its scripts (or stops them). */
  async function appAction(what) {
    if (what === "convert_ebook") convertEbook([opened.path]);
    else if (what === "adoc_pdf") makeExport(true, "adoc_pdf", [opened.path]);
    else if (what === "page_scripts") pageScripts(opened.path);
    else if (what.startsWith("settings:")) ui.modal = { kind: "settings", section: what.slice(9) };
    else if (what.startsWith("copy:")) {
      try {
        await invoke("copy_text", { text: what.slice(5) });
        said = t("common.copied");
      } catch (e) {
        said = String(e);
      }
    }
  }

  /** The view before, to tell a new focus or question from the same one again. */
  let view_was = null;
  function show(v) {
    view = v;
    said = "";
    // A stopped preview asks nothing: its link box goes.
    if (!v || v.stopped) link = null;
    if (v?.locked && onlocked) onlocked(v.locked);
    // F1 in a games window: the feature of the game shown (a xiangqi game in a .pgn file is
    // xiangqi's, not chess's).
    if (grab && ui.modal?.kind === "blocks") {
      const family = (v?.blocks ?? []).filter((b) => b.type === "grid").map((b) => boardOf(b.cells)).find((f) => f && f !== "cards");
      if (family) ui.modal.feature = family;
    }
    // The view's focus and its question take the keys only when the preview has them already:
    // never while the user moves through the panels.
    const here = !!root?.contains(document.activeElement) || (grab && !grabbed);
    const first = grab && !grabbed;
    grabbed = true;
    const askNew = JSON.stringify(v?.ask ?? null) !== JSON.stringify(view_was?.ask ?? null);
    const focusNew = JSON.stringify(v?.focus ?? null) !== JSON.stringify(view_was?.focus ?? null);
    view_was = v;
    if (v?.ask) {
      const r = lastPick ?? root?.getBoundingClientRect();
      const box = root?.getBoundingClientRect();
      asked = { ...v.ask, x: r && box ? r.left - box.left + root.scrollLeft : 0, y: r && box ? r.bottom - box.top + root.scrollTop : 0 };
      if (here && askNew) tick().then(() => root?.querySelector(".ask button")?.focus());
    } else asked = null;
    if (v?.focus && here && focusNew) tick().then(() => root?.querySelector(`[data-index="${v.focus.block}"]`)?.focus());
    else if (first) tick().then(() => root?.querySelector("[data-index][tabindex='0']")?.focus());
    // The buttons the menus show follow the view.
    if (here) offer();
  }

  // A button or a move clicked with the mouse gives the keys back to the block the view focuses
  // (the board): the button kept them, and ← → no longer stepped the game (#1455). A session's
  // own buttons, a move's link and an answer only: tabs, sorting and folds keep their keys.
  const refocus = (ev) => {
    const to = view?.focus?.block;
    if (to === undefined || !keysToBoard(ev.target, ev.detail) || !ev.target.closest("[data-button], button.link, .ask button")) return;
    // A web link's click opened the box that asks: it keeps the keys.
    tick().then(() => link || root?.querySelector(`[data-index="${to}"]`)?.focus());
  };

  /** A log's first-use hint (`logs.hint`), shown a few times on its status line. */
  let hint = $state(false);
  $effect(() => {
    const o = opened;
    gone = false;
    hint = false;
    if (o.kind === "log" || o.kind === "jsonl") invoke("hint_once", { id: "log_view" }).then((h) => (hint = h && opened === o), () => {});
    untrack(() => show(o.view));
    return () => {
      gone = true;
      dropAll();
      invoke("preview_close", { id: o.id });
    };
  });

  // Work going on by itself (a list filling): a tick about four times a second, the next one
  // only once the last is answered.
  $effect(() => {
    busy = !!view?.busy && !view?.stopped;
    if (!busy || asleep) return;
    let stop = false;
    let n;
    const beat = () => (n = setTimeout(() => !stop && (proposing ? Promise.resolve() : send("tick")).then(() => !stop && beat()), 250));
    beat();
    return () => {
      stop = true;
      clearTimeout(n);
    };
  });

  /** The view's buttons for Shift+F10, F9 and F1, while the preview has the focus; with a text
   *  focused, its own keys too (G, L, W from F1's list, core's `preview_keys::text_keys`), so
   *  none is reached only by its key (#1576). */
  function offer(e) {
    const text = (e?.target ?? document.activeElement)?.closest?.(".blk.text");
    ui.preview = {
      help: opened.help,
      keys: text ? (opened.help ?? []).filter(([k]) => ["G", "L", "W"].includes(k)).map(([key, label]) => ({ key, label, run: () => ownKey(text, key.toLowerCase()) })) : [],
      buttons: buttonsOf(view)
        .filter((b) => b.enabled)
        // A plugin's name before its labels, so none passes for one of Coxswain's own commands.
        .map((b) => ({ label: opened.plugin ? t("preview.by", { name: opened.plugin, label: b.label }) : b.label, key: keyShown(b.key ?? ""), run: () => press(b) })),
    };
  }
  /** A text's own key run from a menu: given to that text, as if pressed there. */
  function ownKey(text, key) {
    tick().then(() => {
      text.focus();
      text.dispatchEvent(new KeyboardEvent("keydown", { key, bubbles: true, cancelable: true }));
    });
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
    if (link) {
      // Enter and Space are the focused button's own; nothing else reaches the preview.
      if (k === "Esc" || k === "Tab" || k === "Shift+Tab") {
        e.preventDefault();
        e.stopPropagation();
        if (k === "Esc") linkDone(false);
        else {
          const [open, cancel] = root.querySelectorAll(".link-ask[role=dialog] button");
          (document.activeElement === open ? cancel : open)?.focus();
        }
      } else if (k !== "Enter" && k !== "Space") e.stopPropagation();
      else if (e.repeat || !linkArmed) e.preventDefault();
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
    if (k === "Tab" || k === "Shift+Tab") {
      const by = k === "Tab" ? 1 : -1;
      // Tab: the next or the previous part that takes keys (a block, a button, a choice, a
      // tab strip), by where it sits on the page from the focused element.
      // A link is a stop of its own in a block with no cursor (a note, a wrapped text: a
      // rendered document); a text with a cursor takes Enter on the link's line.
      const stops = [...root.querySelectorAll("[data-index][tabindex='0'], [data-index] button[data-button]:not(:disabled), [data-index] select, [data-index] input, [data-index] button.link")].filter((x) => !x.matches("button.link") || x.closest("[data-index]").hasAttribute("data-links"));
      // `stops` is in document order: the focused element's place, or where it would be.
      let at = stops.indexOf(e.target);
      if (at < 0) {
        const later = stops.findIndex((x) => !!(e.target.compareDocumentPosition(x) & Node.DOCUMENT_POSITION_FOLLOWING));
        at = (later < 0 ? stops.length : later) - (by > 0 ? 1 : 0);
      }
      const next = stops[around(at, by, stops.length)];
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
      // A held key runs a page's scripts once, not on and off at the key's repeat rate.
      if (e.repeat && b.id === "app:page_scripts") return;
      press(b);
    }
  }

  /** A popup whole in sight, also in a preview that is scrolled: its focused button alone
   *  would leave the question, or the link's address, above the top (#1998). */
  const reveal = (el) => el.scrollIntoView({ block: "nearest" });

  function answer(i) {
    asked = null;
    pickedIn?.focus();
    send({ answer: i });
  }
</script>

<!-- svelte-ignore a11y_no_noninteractive_element_interactions -->
<div class="blocks block-keys" class:fit role="region" aria-label={view?.title || ""} bind:this={root} onkeydown={keydown} onclick={refocus} onfocusin={offer} onfocusout={leave} onpointerdowncapture={() => (gesture = Date.now())} onkeydowncapture={() => (gesture = Date.now())} onkeyup={() => link && (linkArmed = true)}>
  {#if view?.stopped}
    <p class="stopped">{t("preview.stopped", { why: view.stopped })}</p>
    <button onclick={() => send("open_again")}>{t("preview.open_again")}</button>
  {:else if view}
    {#if view.title}<h4>{view.title}</h4>{/if}
    <div class="body">
      {#if view.blocks[0]}<Block {view} index={0} {ctx} />{/if}
    </div>
    {#if said || view.status || busy || hint}<p class="status">{said || view.status}{#if hint && !said}<span>{t("logs.hint")}</span>{/if}{#if busy}<span class="busy">{t("preview.reading")}</span>{/if}</p>{/if}
    {#if asked}
      <div class="ask" {@attach reveal} role="menu" aria-label={asked.question} style:left="{asked.x}px" style:top="{asked.y}px">
        <p>{asked.question}</p>
        {#each asked.options as o, i (i)}
          {@const s = symbol(o.includes(":") ? o : "")}
          <button role="menuitem" onclick={() => answer(i)}>{#if s.text}<span class={s.cls}>{s.text}</span>{:else}{o}{/if}</button>
        {/each}
      </div>
    {/if}
    {#if picking}
      <form class="link-ask pick-file" {@attach reveal} aria-label={picking.prompt} onsubmit={(ev) => (ev.preventDefault(), pickDone(picking.value))}>
        <p>{picking.prompt}</p>
        <input class="mono" spellcheck="false" bind:value={picking.value} onkeydown={(ev) => ev.key === "Escape" && (ev.stopPropagation(), pickDone(null))} />
        <button class="primary" type="submit" disabled={!picking.value.trim()}>{t("action.open")}</button>
        <button type="button" onclick={() => pickDone(null)}>{t("common.cancel")}</button>
      </form>
    {/if}
    {#if link}
      <div class="link-ask" {@attach reveal} role="dialog" aria-label={t("preview.open_in_browser")}>
        <p>{opened.plugin ? t("preview.by", { name: opened.plugin, label: t("preview.open_in_browser") }) : t("preview.open_in_browser")}</p>
        <p class="host"><bdi>{link.host}</bdi></p>
        <p class="address"><bdi>{link.href}</bdi></p>
        <button class="primary" onclick={() => linkDone(true)}>{t("action.open")}</button>
        <button onclick={() => linkDone(false)}>{t("common.cancel")}</button>
      </div>
    {/if}
  {:else}
    <p class="hint">{t("preview.reading")}</p>
  {/if}
</div>

<style>
  .blocks { position: relative; display: flex; flex-direction: column; height: 100%; min-height: min(100%, 14em); box-sizing: border-box; padding: 0.4em; gap: 0.3em; overflow: auto; }
  /* A split that is the whole view and higher than it (its parts keep 4em) scrolls here, not over
     the status line (#1998). */
  .body { flex: 1; min-height: 0; display: flex; flex-direction: column; overflow: auto; }
  /* A picture, a player or a note with its facts: as high as they are, so what the preview shows
     under them (Convert or edit pictures) sits right below, as in 2.40 (#1573). */
  .blocks.fit { height: auto; min-height: 0; flex-shrink: 0; overflow: visible; }
  .blocks.fit .body, .blocks.fit :global(.blk), .blocks.fit :global(.part), .blocks.fit :global(.split) { flex: none !important; }
  /* A part as high as what it holds needs no floor (`Block.svelte`'s 4em): nothing is added under it. */
  .blocks.fit :global(.part) { min-height: 0 !important; }
  h4 { margin: 0; }
  .status { margin: 0; color: var(--hidden-fg); font-size: 0.9em; display: flex; gap: 1em; }
  .busy { font-style: italic; }
  .stopped { color: var(--alert-fg); }
  .ask, .link-ask { position: absolute; z-index: 5; background: var(--dialog-bg); color: var(--dialog-fg); border: 1px solid var(--border-fg); border-radius: var(--r); box-shadow: var(--shadow); padding: 0.4em; display: flex; flex-wrap: wrap; gap: 0.3em; max-width: 90%; }
  .ask p, .link-ask p { flex-basis: 100%; margin: 0 0 0.2em; overflow-wrap: anywhere; }
  .link-ask { left: 1em; top: 2em; }
  .pick-file input { flex-basis: 100%; min-width: 24em; }
  .host { font-weight: bold; font-size: 1.15em; word-break: break-all; }
  .address { font-family: var(--mono-font); word-break: break-all; max-height: 6em; overflow: auto; }
  .piece, .stone { font-size: 1.6em; line-height: 1; }
</style>
