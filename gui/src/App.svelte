<script>
  import { untrack, onMount, tick } from "svelte";
  import { getCurrentWindow } from "@tauri-apps/api/window";
  import { getCurrentWebview } from "@tauri-apps/api/webview";
  import { listen } from "@tauri-apps/api/event";
  import { ui, withChanges, openFind, init, gamesOf, tab, pane, otherTab, item, load, cd, up, openHistory, openSnapshots, openPackage, openGitView, switchBranch, newBranch, gitTool, openGitConfig, keyOf, makeSearchable, stopSearchable, watchJob, stopJob, makeExport, stopExport, pageScripts, pageScriptsFollow, scanViruses, stopViruses, longFiles, pauseReading, convertMedia, stopMedia, previewWith, makeChecksums, verifyChecksums, stopWork, splitFile, joinParts, convertEbook, stopEbook, transcribe, openSpace, openReplace, openAttrs, addTab, closeTab, moveTab, moveTabOther, goBack, goForward, openItem, pickItem, ociIndex, toggleMark, mark, pick, sortTab, readWhenShown, targets, reloadAll, refreshDisks, snapshot, setTheme, themeIds, themeName, nextView, measureFolders, columnMenu, subject, subjectCursor, hooks, refreshUndo, actionLabel, visibleTabs, compareFolders, remoteRun, stopRemote, refreshBin, openBin, openStorage, binAct, openManual, oddName } from "./app.svelte.js";
  import { failure } from "./errors.js";
  import { invoke, textWindowIn, watchList, keyString, basename, isOdd, parent, quote, isArchive, diskName, packFormat, LOCKED, inside, keyOwner, fkeyAction, setModulesOff, moduleOff } from "./lib.js";
  import { t, tn, num } from "./i18n.svelte.js";
  import Sidebar from "./Sidebar.svelte";
  import Pane from "./Pane.svelte";
  import Preview from "./Preview.svelte";
  import Splitter from "./Splitter.svelte";
  import Dialogs from "./Dialogs.svelte";
  import Duplicates from "./Duplicates.svelte";
  import Space from "./Space.svelte";
  import BlocksWindow from "./BlocksWindow.svelte";
  import Editor from "./Editor.svelte";
  import Compare from "./Compare.svelte";
  import Settings from "./Settings.svelte";
  import SetupSearch from "./SetupSearch.svelte";
  import Guide from "./Guide.svelte";
  import Manual from "./Manual.svelte";
  import PickBar from "./PickBar.svelte";
  import { isPressing, roomForTip, watchForTips } from "./tips.js";

  let dialogs = $state();
  let panes = $state([]);
  let cmdInput = $state();
  let main = $state();
  /** Command/script output shown in the preview pane. */
  let output = $state(null);
  let notesFocus = $state(false);
  let ready = $state(false);

  let update = $state(null);
  // A mistake in config.toml or a problem with search is said in the status line; the rest
  // waits under What's new.
  const problem = $derived(ui.news.notices.find(isPressing));
  let updatingImage = $state(false);
  // A newer build of a pulled image: Update pulls it and removes the old copy; × is Not now.
  async function updateImage(n) {
    updatingImage = true;
    try {
      await invoke("image_update", { image: n.image });
      ui.news.notices = ui.news.notices.filter((x) => x.id !== n.id);
    } catch (e) {
      ui.status = String(e);
    }
    updatingImage = false;
  }
  const newsCount = $derived(ui.news.notices.length + ui.news.unread.length);
  function actOn(n) {
    // config.toml at the mistake's line; the notice stays until the file is mended.
    if (n.config_line) return openConfigAt(n);
    if (n.settings) ui.modal = { kind: "settings", section: n.settings };
    dismissNotice(n);
  }
  const openConfigAt = (n) => invoke("open_config_at", { line: n.config_line }).catch((e) => (ui.status = String(e)));
  // An error on the status line in plain words, its first line only (coxswain_core::fs::plain,
  // which puts the whole of it in helper.log).
  $effect(() => {
    const said = ui.status;
    if (said) invoke("plain_error", { raw: String(said) }).then((p) => ui.status === said && p !== said && (ui.status = p), () => {});
  });
  const dismissNotice = (n) => invoke("dismiss_notice", { id: n.id }).then(() => (ui.news.notices = ui.news.notices.filter((x) => x.id !== n.id)), (e) => (ui.status = String(e)));
  init().then(
    () => {
      // Pick mode: Enter chooses, and what would change files only says why not (the backend
      // refuses those commands too, whatever sends them).
      if (ui.cfg.pick) {
        actions.open = () => pickItem(tab());
        for (const n of ui.cfg.pick_refused) actions[n] = () => (ui.status = t("pick.refused"));
      }
      ready = true;
      // Once a day (check_update itself throttles), so a window left open for weeks still hears.
      const check = () => invoke("check_update").then((v) => (update = v), () => {});
      check();
      setInterval(check, 3600e3);
      // What can be turned on, and the title with the version and the kinds of search on.
      const tell = () =>
        invoke("notices").then((n) => {
          ui.news = { notices: n.notices, unread: n.unread };
          invoke("set_title", { title: n.title }).catch(() => {});
        }, () => {});
      tell();
      setInterval(tell, 10e3);
      watchForTips(ui, () => invoke("tip_next"));
      // Free space changes and disks come and go: read the drives again while the window is
      // in view, and when it comes back to the front.
      setInterval(() => document.hidden || refreshDisks(), 30e3);
      window.addEventListener("focus", () => refreshDisks());
    },
    (e) => (ui.status = String(e)),
  );

  // Save the session a moment after anything in it changes; a failure is told once, until a
  // save works again.
  let saveFailed = false;
  const saveSession = (session) =>
    invoke("save_session", { session }).then(
      () => (saveFailed = false),
      (e) => saveFailed || ((saveFailed = true), (ui.status = String(e))),
    );
  $effect(() => {
    // A picker leaves the session as it was: its tabs are not saved.
    if (!ready || ui.cfg.pick) return;
    const snap = JSON.stringify(snapshot());
    const timer = setTimeout(() => saveSession(JSON.parse(snap)), 600);
    return () => clearTimeout(timer);
  });

  // The sealed views' self-check, only when the app runs it (gui/src-tauri/src/sealed_check.rs).
  onMount(() => {
    invoke("sealed_check").then((plan) => plan && import("./sealedCheck.js").then((m) => m.run(plan)));
  });

  // Closing the window (its button, the window manager's key, Quit): unsaved text in the editor
  // or Compare is asked about first, that window's own question, and the app closes after Save or
  // Don't save; the session is written now, not 600 ms later. A picker just closes.
  onMount(() => {
    const off = getCurrentWindow().onCloseRequested(async (e) => {
      if (ui.cfg.pick) return;
      try {
        const w = textWindowIn(ui.modal);
        if (w && ui.modal !== w) (ui.modal = w), await tick();
        if (w?.dirty?.()) return void (invoke("quit_asking"), w.tryClose(true), e.preventDefault());
        if (ready) await saveSession(snapshot());
      } catch (err) {
        // The window still closes: a failure here must not keep it open.
        console.error(err);
      }
    });
    return () => off.then((f) => f());
  });

  // Folders open in any tab reread themselves when something changes in them; so does a
  // repository's `.git` or Mercurial's store (a commit, a checkout; not `.hg` itself, which every
  // `hg status` touches), or Jujutsu's operation heads (any jj command), so
  // the status and the last-commit column follow.
  const allTabs = () => ui.panes.flatMap((p) => p.tabs);
  let watchSeq = 0;
  const gitDirs = (t) => (t.git ? [`${t.git.root}${ui.cfg.sep}.git`, [t.git.root, ".hg", "store"].join(ui.cfg.sep), [t.git.root, ".jj", "repo", "op_heads", "heads"].join(ui.cfg.sep)] : []);
  $effect(() => {
    if (!ready) return;
    // The bin's own folders too, so its row and a tab showing it follow what goes in.
    // Numbered: the app watches the newest call's folders, whichever reaches it first.
    invoke("watch_dirs", { dirs: watchList(allTabs(), gitDirs, ui.bin?.watch ?? []), seq: ++watchSeq }).catch((e) => (ui.status = String(e)));
  });
  // Settings saved behind the page's back (the built-in model's download turned meaning on).
  listen("config-changed", async () => {
    ui.cfg = await invoke("get_config");
    setModulesOff(ui.cfg.viewer_modules, ui.cfg.settings.modules_off, ui.cfg.modules);
  });
  // A tab in the background is read again when it is shown.
  listen("dir-changed", (ev) => {
    if (ui.bin?.watch?.some((d) => ev.payload.includes(d))) refreshBin();
    const shown = visibleTabs();
    // A tab whose first listing is under way is left to it: read again, it would lose the way
    // to the folder above when its saved folder is gone (`readWhenShown`).
    for (const t of allTabs()) if (ev.payload.includes(t.dir) || gitDirs(t).some((g) => ev.payload.includes(g))) shown.includes(t) ? !(t.items.loading && !t.items.shown) && load(t) : (t.unread = true);
  });
  $effect(() => {
    if (ready) for (const t of visibleTabs()) if (t.unread) readWhenShown(t);
  });
  // A page's scripts run only while the cursor is on it (#1565).
  $effect(() => pageScriptsFollow(item(tab())?.path));
  // A copy, move, delete or undo has ended: the folders it changed things in are measured again.
  listen("sizes-changed", (ev) => {
    for (const t of allTabs()) {
      const stale = Object.keys(t.sizes).filter((f) => ev.payload.some((p) => inside(p, f, ui.cfg.sep)));
      if (stale.length) measureFolders(t, stale);
    }
  });

  // Files dragged in from other applications, or from a pane (the drag is native, see dragOut).
  // The position is in CSS pixels on GTK and macOS, in device pixels on Windows. Under it: a
  // pane, and a folder row or a sidebar place (`data-drop`), which a drop goes into.
  const dropAt = ({ x, y }) => {
    const k = ui.cfg.sep === "\\" ? devicePixelRatio : 1;
    const el = document.elementFromPoint(x / k, y / k);
    const pane = el?.closest("[data-pane]");
    return { pane: pane ? Number(pane.dataset.pane) : null, dir: el?.closest("[data-drop]")?.dataset.drop ?? null };
  };
  const mac = /Macintosh/.test(navigator.userAgent);
  let entered = [];
  getCurrentWebview().onDragDropEvent(async ({ payload: p }) => {
    if (p.type === "leave") return void (ui.dropPane = ui.dropDir = null);
    if (p.type === "enter") entered = p.paths;
    const paths = p.paths ?? entered;
    const at = p.position ? dropAt(p.position) : { pane: null, dir: null };
    // Not into a folder that is itself dragged.
    const into = at.dir && !paths.includes(at.dir) && !ui.drag?.paths.includes(at.dir) ? at.dir : null;
    const ro = at.pane === null ? null : readOnlyKey(tab(at.pane));
    if (p.type !== "drop") {
      ui.dropPane = ro || into ? null : at.pane;
      ui.dropDir = ro ? null : into;
      return;
    }
    ui.dropPane = ui.dropDir = null;
    const dest = into ?? (at.pane === null ? null : tab(at.pane).dir);
    if (!dest || !paths.length) return;
    if (ro) return void (ui.status = t(ro));
    // From a pane: from where the files really are (an archive, a history), as F5 there.
    const own = ui.drag && ui.drag.real.length === paths.length && ui.drag.real.every((x, i) => x === paths[i]) ? ui.drag : null;
    const from = own ? own.paths : paths;
    if (from.every((x) => parent(x) === dest)) return; // dropped where it came from
    const n = describe(from);
    const fixed = own ? readOnlyKey(own.tab) : null;
    // The system hands a name that is no text over changed: never the file it then looks like.
    const sure = invoke("drop_sure", { paths });
    sure.catch(() => {});
    const go = (isMove) => (isMove && fixed ? (ui.status = t(fixed)) : transferTo(from, dest, dest, isMove, n));
    const [copy, mv] = await invoke("drop_keys").catch(() => [false, false]);
    try {
      await sure;
    } catch (err) {
      // Whole: it names the file.
      return void (ui.modal = { ...failure(t("app.drop_title", { what: n, folder: basename(dest) || dest }), err), text: String(err), details: "" });
    }
    if (copy !== mv) return go(mv);
    const hint = await invoke("hint_once", { id: "drop_keys" }).catch(() => false);
    ui.modal = {
      kind: "menu",
      feature: "drag_and_drop",
      title: t("app.drop_title", { what: n, folder: basename(dest) || dest }),
      note: hint ? t("hint.drop_keys", { copy: mac ? "Option" : "Ctrl", move: mac ? "Command" : "Shift" }) : "",
      direct: true,
      filter: "",
      cursor: 0,
      items: [
        { key: "c", label: t("app.copy_here"), icon: "\u{f0c5}", run: () => go(false) },
        { key: "m", label: t("app.move_here"), icon: "\u{f0b2}", run: () => go(true) },
      ],
    };
  });

  const describe = (paths) => (paths.length === 1 ? `"${basename(paths[0])}"` : tn("items", paths.length));
  const move = (d) => {
    const t = tab();
    t.cursor = Math.max(0, Math.min(t.items.length - 1, t.cursor + d));
  };
  const pageSize = () => {
    const rows = document.querySelector(".pane.active .rows, .pane.active .col.current");
    const row = rows?.querySelector('[role="option"]');
    return row ? Math.max(1, Math.floor(rows.clientHeight / row.offsetHeight) - 1) : 20;
  };

  /** A field to fill in, its button named by what it does (`ok`: Copy, Create …); `feature`:
   *  what F1 in it shows (`coxswain_core::features`). */
  function prompt(title, label, value, ok, run, feature) {
    ui.modal = { kind: "input", title, label, value, ok, run, feature };
  }


  /** The title over what failed of `paths` (as coxswain_core::undo::failure_title): for one
   *  item "Could not copy …", for several how many went through and how many did not. `kind`
   *  is copy, move, extract, trash, delete or pack; a pack is one archive, all or nothing. */
  function failTitle(kind, paths, what) {
    const all = paths.length;
    if (all <= 1) return t(`error.${kind}`, { what });
    return (lines) => {
      // One whose name is no text has the whole of it refused before anything is done.
      const failed = kind === "pack" || paths.some(isOdd) ? all : Math.min(lines, all);
      const p = { done: num(all - failed), all: num(all) };
      return { copy: () => tn("error.counted_copy", failed, p), move: () => tn("error.counted_move", failed, p), extract: () => tn("error.counted_extract", failed, p), trash: () => tn("error.counted_trash", failed, p), delete: () => tn("error.counted_delete", failed, p), pack: () => tn("error.counted_pack", failed, p) }[kind]();
    };
  }

  /** Run `start(password, only)`, saying meanwhile that `what` is being worked on; when only
   *  locked archives were in the way (every failure says so), ask for the password and run it
   *  again with that, for just the paths that failed. The password lives only in this call.
   *  A failure is shown under `fail`, which says what could not be done. */
  async function op(start, ok, what, fail, password = null, only = null) {
    ui.status = t("status.busy", { what });
    const ended = watchJob(ui.status);
    try {
      // Stopped: how far it got, instead of done.
      const stopped = await (typeof start === "function" ? start(password, only) : start);
      await refreshUndo(typeof stopped === "string" ? stopped : ok);
    } catch (e) {
      // What went well of it can be undone.
      refreshUndo();
      // Failures come one per line, `path: locked: …`.
      const lines = String(e).split("\n");
      if (typeof start === "function" && lines.every((l) => l.endsWith(LOCKED))) {
        const locked = lines.map((l) => l.slice(0, -(LOCKED.length + 2)));
        // Nothing is being worked on while the password is asked for (and after Esc).
        ui.status = "";
        ui.modal = {
          kind: "input",
          secret: true,
          title: t("archive.locked_title"),
          label: t(password === null ? "archive.locked_label" : "archive.locked_again"),
          value: "",
          ok: t("verb.unlock"),
          run: (pw) => op(start, ok, what, fail, pw, locked),
        };
        return;
      }
      ui.status = "";
      // A title made from how many failed: one line each.
      ui.modal = failure(typeof fail === "function" ? fail(lines.length) : fail, e);
    } finally {
      ended();
    }
    await Promise.all(ui.panes.flatMap((p) => p.tabs).map((t) => t.marks.count && mark(t, "none")));
    await reloadAll();
  }

  /** F8 refused by folders on the way open to other users (#1264): the failure says why, and
   *  when they are the user's own, offers to close them (`chmod go-w`) and move to the bin. */
  async function offerClose(paths, trash) {
    const m = ui.modal;
    if (m?.kind !== "message") return;
    const way = await invoke("bin_open_way", { paths }).catch(() => null);
    if (!way || ui.modal !== m) return;
    const [why, fix, kept] = way;
    const close = async () => {
      // Closed first: a second click does not run it twice.
      if (ui.modal?.fix?.run !== close) return;
      ui.modal = null;
      try {
        await invoke("bin_close_way", { paths: kept });
      } catch (e) {
        ui.modal = failure(t("bin.failed"), e);
        return;
      }
      await trash(kept);
    };
    ui.modal = { ...m, notes: [why, ...(m.notes ?? [])], fix: fix ? { label: fix, run: close } : null };
  }

  /** Copy or move `paths` (named relative to `base`) to `dest`, with its status line and error. */
  /** Whether `dest` is the bin's panel or under it: nothing goes there (a real `@bin` folder
   *  would hide the bin), said on the status line. */
  const intoBin = (dest) => {
    const b = ui.bin?.path;
    const no = !!b && (dest === b || dest.startsWith(b + ui.cfg.sep));
    if (no) ui.status = t("bin.read_only");
    return no;
  };
  const transferTo = (paths, base, dest, isMove, what = describe(paths)) =>
    intoBin(dest) ||
    (isOdd(dest) && ((ui.status = oddName(dest)), true)) ||
    op((password, only) => invoke(isMove ? "rename" : "copy", { paths: only ?? paths, base, dest, password }), t(isMove ? "status.moved" : "status.copied", { what }), what, failTitle(isMove ? "move" : "copy", paths, what));

  async function transfer(isMove, dest = otherTab().dir) {
    const paths = await targets();
    if (!paths.length) return;
    const what = describe(paths);
    prompt(t(isMove ? "dialog.move" : "dialog.copy", { what }), t("dialog.to"), dest, t(isMove ? "verb.move" : "verb.copy"), (d) => {
      if (d.trim()) transferTo(paths, tab().dir, d, isMove, what);
    }, isMove ? "move_and_rename" : "copy");
    // Into an archive it is written anew beside itself: the dialog says when room may be short.
    const m = ui.modal;
    if (otherTab().archive) invoke("pack_room", { paths, base: tab().dir, dest }).then((room) => room && ui.modal === m && (m.room = room), () => {});
  }

  async function remove(forever) {
    const paths = await targets();
    if (!paths.length) return;
    const what = describe(paths);
    // For good inside an archive (it is written anew without them) and where the trash cannot
    // take them (Termux, illumos: another filesystem), then asked even when not confirmed.
    const inside = tab().archive;
    let plan;
    try {
      plan = await invoke("delete_plan", { paths, forever, inside: !!inside });
    } catch (e) {
      ui.status = String(e);
      return;
    }
    const gone = plan.forever;
    // Where the trash gives nothing back, the status line says so.
    const said = gone ? t("status.deleted", { what }) : ui.cfg.trash_restores ? t("status.trashed", { what }) : `${t("status.trashed", { what })} · ${t("undo.no_restore_hint", { key: ui.cfg.actions.undo?.[1] ?? "" })}`;
    const trash = (list) => op((password, only) => invoke("delete", { paths: only ?? list, forever: gone, password }), said, what, failTitle(gone ? "delete" : "trash", list, what));
    const run = async () => {
      await trash(paths);
      if (!gone) offerClose(paths, trash);
    };
    const text = t(plan.question, { what, archive: inside ? basename(inside) : "" });
    if (ui.cfg.confirm_delete || plan.must_confirm) ui.modal = { kind: "confirm", title: t("dialog.delete"), text, ok: t(gone ? "common.delete" : "app.move_to_trash"), run, feature: "delete" };
    else run();
  }

  async function clip(cut) {
    const paths = await targets();
    if (!paths.length) return;
    try {
      await invoke("clip_set", { paths, cut });
      ui.status = t(cut ? "app.clip_cut" : "app.clip_copied", { what: describe(paths) });
    } catch (e) {
      ui.status = String(e);
    }
  }

  function showOutput(title, text) {
    ui.lastOutput = text;
    output = { title, text };
    ui.showPreview = true;
  }

  /** `ask` (a command's invoke) with the status bar saying `what` runs, and Stop (Esc). */
  const runs = [];
  async function running(what, ask) {
    runs.push(what);
    ui.running = { what };
    try {
      return await ask;
    } finally {
      runs.splice(runs.indexOf(what), 1);
      // The newest still running is named.
      ui.running = runs.length ? { what: runs[runs.length - 1] } : null;
    }
  }
  const stopRun = () => invoke("run_stop");

  async function runShell(command, dir) {
    const text = await running(command, invoke("run_command", { cmd: command, dir })).catch(String);
    showOutput(command, text);
    reloadAll();
  }

  async function runCmdline() {
    const c = ui.cmd.trim();
    ui.cmd = "";
    if (!c) return;
    if (c === "cd" || c.startsWith("cd ")) {
      const arg = c.slice(2).trim().replace(/^["']|["']$/g, "") || "~";
      return cd(tab(), await invoke("resolve_path", { base: tab().dir, input: arg }));
    }
    runShell(c, tab().dir);
  }

  function markGroup(sel) {
    prompt(t(sel ? "app.mark_files" : "app.unmark_files"), t("app.matching"), "*", t(sel ? "verb.mark" : "verb.unmark"), (v) => {
      mark(tab(), { glob: { patterns: v, on: sel } });
    }, "marking");
  }

  function cycleTab(d) {
    const p = pane();
    p.active = (p.active + d + p.tabs.length) % p.tabs.length;
  }

  function sortBy(k) {
    const t = tab();
    t.reverse = t.sort === k && !t.reverse;
    t.sort = k;
    sortTab(t);
  }

  async function runScript(s) {
    const tb = tab();
    const e = item(tb);
    const file = e && e.name !== ".." ? e.path : null;
    const selected = tb.marks.count ? (await pick(tb, "marked")).map((x) => x.path) : [];
    // `shown`: the command the user saw and said yes to; the app runs it only if it is still that.
    const go = (shown) =>
      running(s.label, invoke("run_script", { user: s.user, label: s.label, path: s.path, dir: tb.dir, file, selected, shown })).then(
        (text) => {
          // A terminal opened, say: no empty window to close.
          if (s.wait || text.trim()) showOutput(s.label, text);
          reloadAll();
        },
        (err) => (ui.status = String(err)),
      );
    // An entry that may give a file's name to a program that reads it as code shows the exact
    // command first (#1871).
    let command = null;
    if (s.user != null) {
      try {
        command = await invoke("user_ask", { user: s.user, label: s.label, dir: tb.dir, file, selected });
      } catch (err) {
        return void (ui.status = String(err));
      }
    }
    if (command == null) return go(null);
    ui.modal = { kind: "confirm", feature: "user_menu", title: s.label, text: t("usermenu.ask"), command, ok: t("usermenu.run"), run: () => go(command) };
  }

  /** In a git history, a ZFS snapshot (or its list) nothing changes, nor in a package's list of
   *  files or a disk image: said at once, not after a prompt. */
  const readOnly = () => {
    const key = readOnlyKey(tab());
    if (key) ui.status = t(key);
    return !!key;
  };
  const readOnlyKey = (tb) => (tb.bin ? "bin.read_only" : tb.storage ? "storage.read_only" : tb.history ? "history.read_only" : tb.snapshot ? "zfs.read_only" : tb.package ? "pkg.read_only" : tb.diskImage ? "disk_image.read_only" : tb.nested ? "archive.nested_read_only" : null);

  const actions = {
    quit: () => getCurrentWindow().close(),
    up: () => move(-1),
    down: () => move(1),
    page_up: () => move(-pageSize()),
    page_down: () => move(pageSize()),
    home: () => (tab().cursor = 0),
    end: () => (tab().cursor = tab().items.length - 1),
    open: () => openItem(tab()),
    parent: () => up(tab()) && cd(tab(), up(tab())),
    history: () => openHistory(),
    history_all: () => openHistory(undefined, "all"),
    history_upstream: () => openHistory(undefined, "upstream"),
    snapshots: () => openSnapshots(),
    package: () => openPackage(),
    bin: () => openBin(),
    cloud_storage: () => openStorage(),
    bin_restore: () => binAct("restore"),
    bin_delete: () => binAct("delete"),
    bin_empty: () => binAct("empty"),
    // The flags are set in Properties.
    flags: () => actions.properties(),
    branches: () => openGitView(),
    worktrees: () => openGitView(true),
    switch_branch: () => switchBranch(),
    new_branch: () => newBranch(),
    fetch: () => remoteRun("fetch"),
    pull: () => remoteRun("pull"),
    git_tool: () => gitTool(),
    git_config: () => openGitConfig(),
    // The preview with who changed each line; a function's history is asked there or in the editor.
    blame: () => {
      const e = item();
      if (!e || e.is_dir || e.name === "..") return;
      ui.previewBlame = !(ui.previewBlame && ui.showPreview);
      ui.showPreview = true;
    },
    line_history: () => (ui.status = t("blame.history_where_gui", { view: keyOf("view"), edit: keyOf("edit_here"), key: keyOf("line_history") })),
    searchable_pdf: () => makeSearchable(),
    convert_media: () => convertMedia(0),
    edit_pictures: () => convertMedia(1),
    convert_geodata: () => convertMedia(2),
    export_model: () => convertMedia(3),
    convert_ebook: () => convertEbook(),
    export_kicad: () => convertMedia(4),
    make_checksums: () => makeChecksums(),
    verify_checksums: () => verifyChecksums(),
    transcribe: async () => transcribe(await targets()),
    split_file: () => splitFile(),
    join_parts: () => joinParts(),
    adoc_pdf: () => makeExport(true),
    page_scripts: () => pageScripts(),
    drawio_export: () => makeExport(false),
    scan_viruses: () => scanViruses(),
    preview_with: () => previewWith(),
    // The preview pane shows the log, following it (Preview.svelte's door reads `ui.followLog`).
    follow_log: () => {
      const e = item(tab());
      if (!e || e.is_dir) return;
      ui.followLog = e.path;
      ui.showPreview = true;
    },
    long_files: () => longFiles(),
    chess: async () => {
      const e = item(tab());
      // The games module off: said, nothing opened.
      const off = moduleOff("chess");
      const row = off && ui.cfg.modules.find((m) => m.id === off);
      if (off) return void (ui.status = t(row && !row.built ? "modules.not_built_notice" : "modules.off_notice", { module: row?.label ?? off, key: ui.cfg.actions.settings?.[1] ?? "" }));
      if (!(e && !e.is_dir && (await gamesOf(e)))) ui.status = t("chess.not_chess");
    },
    space_view: () => openSpace(),
    switch_panel: () => ui.dual && (ui.activePane ^= 1),
    mark: () => {
      toggleMark(tab(), tab().cursor);
      move(1);
    },
    mark_group: () => markGroup(true),
    unmark_group: () => markGroup(false),
    // As in a file explorer: everything in the folder, files and folders, but `..`.
    mark_all: () => mark(tab(), "all"),
    invert_marks: () => mark(tab(), "invert"),
    search: () => openFind("all"),
    search_text: () => openFind("in_files"),
    ask: () => openFind("ask"),
    refresh: async () => {
      await reloadAll();
      ui.status = t("status.refreshed");
    },
    swap_panels: () => {
      ui.panes = [ui.panes[1], ui.panes[0]];
      ui.activePane ^= 1;
    },
    // Ctrl+O hid NC's panels; here it switches between one and two panes.
    toggle_panels: () => (ui.dual = !ui.dual),
    toggle_hidden: () => {
      ui.showHidden = !ui.showHidden;
      reloadAll();
    },
    goto_left: () => panes[0]?.editPath(),
    goto_right: () => (ui.dual ? panes[1] : panes[0])?.editPath(),
    same_dir: () => ui.dual && cd(tab(ui.activePane ^ 1), tab().dir),
    sort_name: () => sortBy("name"),
    sort_ext: () => sortBy("ext"),
    sort_time: () => sortBy("time"),
    sort_size: () => sortBy("size"),
    copy_path: () => {
      const e = item();
      if (!e || e.name === "..") return;
      if (isOdd(e.name)) return void (ui.status = oddName(e.name));
      ui.cmd = (ui.cmd && !ui.cmd.endsWith(" ") ? ui.cmd + " " : ui.cmd) + quote(e.name, ui.cfg.sep === "\\") + " ";
      cmdInput?.focus();
    },
    // F3 toggles the preview, as NC's F3 toggled its viewer; Esc closes it too.
    view: () => {
      ui.showPreview = !(ui.showPreview && !output);
      output = null;
    },
    edit: () => {
      const e = item();
      if (!e || e.is_dir) return;
      // Inside an archive the file is not on disk: nothing to edit yet.
      if (tab().archive) return void (ui.status = t("archive.copy_out_hint", { archive: basename(tab().archive) }));
      if (tab().history) return void (ui.status = t("history.read_only"));
      if (tab().snapshot) return void (ui.status = t("zfs.read_only"));
      invoke("edit_path", { path: e.path }).catch((err) => (ui.status = String(err)));
    },
    // The built-in editor, whatever F4 starts.
    edit_here: () => {
      const e = item();
      if (!e || e.is_dir) return;
      if (tab().archive) return void (ui.status = t("archive.copy_out_hint", { archive: basename(tab().archive) }));
      if (tab().history) return void (ui.status = t("history.read_only"));
      if (tab().snapshot) return void (ui.status = t("zfs.read_only"));
      ui.modal = { kind: "editor", path: e.path };
    },
    // Two marked files, else the file under each pane's cursor, the left pane's on the left.
    compare_folders: () => compareFolders(),
    compare_files: async () => {
      const tb = tab();
      const marked = tb.marks.count === 2 ? (await pick(tb, "marked")).filter((x) => !x.is_dir) : [];
      const file = (t) => (t && !t.archive && !t.history ? item(t) : null);
      const fileOf = (e) => (e && !e.is_dir && e.name !== ".." ? e.path : null);
      const pair = marked.length === 2 && !tb.archive && !tb.history ? [marked[0].path, marked[1].path] : [fileOf(file(tab(0))), fileOf(file(tab(1)))];
      if (tb.archive || tb.history) return void (ui.status = t("compare.not_here"));
      if (!pair[0] || !pair[1]) return void (ui.status = t("compare.pick_two"));
      ui.modal = { kind: "compare", left: pair[0], right: pair[1] };
    },
    copy: () => transfer(false),
    move: () => readOnly() || transfer(true),
    rename: () => {
      const tb = tab();
      const e = item(tb);
      if (!e || e.name === ".." || readOnly()) return;
      if (isOdd(e.name)) return void (ui.status = oddName(e.name));
      const what = describe([e.path]);
      // A newline or an escape in the name shows as its picture (␊, ␛), and comes back as it
      // was: text left as shown renames nothing.
      invoke("rename_shown", { name: e.name }).then((shown) =>
        prompt(t("dialog.rename", { what }), t("app.name_label"), shown, t("verb.rename"), async (typed) => {
          const name = typed.trim() ? await invoke("rename_typed", { name: e.name, typed }) : null;
          if (name == null) return;
          await op((password, only) => invoke("rename", { paths: only ?? [e.path], base: tb.dir, dest: name, password }), t("status.renamed", { what }), what, t("error.rename", { what }));
          await load(tb, tb.dir, name);
        }, "move_and_rename"),
      );
    },
    action_menu: () => actionMenu(),
    new_folder: () =>
      readOnly() ||
      prompt(t("dialog.new_folder"), t("app.name_label"), "", t("verb.create"), async (name) => {
        if (!name.trim()) return;
        await op((password) => invoke("mkdir", { base: tab().dir, name, password }), t("status.created", { what: name }), name, t("error.create", { what: name }));
        await load(tab(), tab().dir, name.split(/[\\/]/)[0]);
      }, "new_folder"),
    // In the bin, Delete deletes for good, asked as the bin asks.
    delete: () => (tab().bin ? binAct("delete") : readOnly() || remove(false)),
    undo: async () => {
      if (!ui.undo) return void (ui.status = t("undo.nothing"));
      ui.status = t("status.busy", { what: ui.undo });
      let back = [];
      try {
        let label, refused, next, waits;
        ({ label, refused, next, waits, back } = await invoke("undo"));
        // Refused for a reason that can pass: it is still there to undo, or the one that goes
        // before it now; and what waits for it.
        // How to get past a wait is said the first few times.
        const past = waits && (await invoke("hint_once", { id: "undo_waits" }).catch(() => false)) ? ` · ${t("undo.waits_hint")}` : "";
        const held = waits ? ` · ${t("undo.waits", { what: waits })}${past}` : "";
        ui.status = next ? `${t("undo.menu", { what: next })} · ${t("undo.hint", { key: ui.cfg.actions.undo?.[1] ?? "" })}${held}` : refused.length ? "" : t("undo.done", { what: label });
        if (refused.length) ui.modal = failure(t("undo.partly", { what: label }), refused.join("\n"));
      } catch (e) {
        ui.status = String(e);
      }
      await refreshUndo();
      // The cursor goes on what came back, where its folder is shown.
      await Promise.all(visibleTabs().map((v) => load(v, v.dir, back.find((p) => parent(p) === v.dir))));
    },
    delete_forever: () => (tab().bin ? binAct("delete") : readOnly() || remove(true)),
    clip_copy: () => clip(false),
    clip_cut: () => readOnly() || clip(true),
    paste: async () => {
      if (readOnly()) return;
      const dir = tab().dir;
      try {
        const [n, moved] = await invoke("paste", { dir });
        await refreshUndo(tn(moved ? "app.moved_items" : "app.pasted_items", n));
      } catch (e) {
        refreshUndo();
        ui.modal = failure(t("error.paste"), e);
      }
      reloadAll();
    },
    properties: async () => {
      const e = item();
      if (!e || e.name === ".." || tab().snapshot?.snapshot === null) return;
      ui.status = t("app.reading_properties");
      try {
        const p = await invoke("properties", { path: e.path });
        ui.modal = { kind: "props", props: p, mode: p.mode?.toString(8).padStart(3, "0") ?? "", readonly: p.readonly, flags: Object.fromEntries(p.flags?.user ?? []) };
      } catch (err) {
        ui.modal = failure(t("error.properties", { what: e.name }), err);
      }
      ui.status = "";
    },
    extract: async () => {
      // An OCI image layout's index.json opens as the image, so it unpacks as one too.
      const paths = (await targets()).filter((p) => isArchive(basename(p)) || (ui.cfg.settings.disk_images && diskName(basename(p))) || ociIndex(tab(), { name: basename(p) }));
      if (!paths.length) return void (ui.status = t("app.not_archive"));
      const what = describe(paths);
      prompt(t("app.extract", { what }), t("dialog.to"), otherTab().dir, t("verb.extract"), (d) => {
        if (d.trim() && !intoBin(d)) op((password) => invoke("extract", { paths, base: tab().dir, dest: d, password }), t("app.extracted", { what }), what, failTitle("extract", paths, what));
      }, "pack_and_extract");
    },
    pack: async () => {
      const paths = await targets();
      if (!paths.length) return;
      const what = describe(paths);
      const name = paths.length === 1 ? basename(paths[0]).replace(/\.[^.]*$/, "") || basename(paths[0]) : basename(tab().dir) || "archive";
      // The password lives only in the dialog and this call; the core keeps it for this run.
      ui.modal = {
        kind: "pack",
        title: t("archive.pack_title", { what }),
        label: t("dialog.to"),
        value: `${otherTab().dir}${ui.cfg.sep}${name}${ui.packEnding}`,
        password: "",
        again: "",
        hide: true,
        run: (d, password, hideNames) => {
          const f = packFormat(ui.cfg.pack_formats, d);
          if (f) ui.packEnding = f.endings[0];
          if (d.trim() && !intoBin(d)) op(invoke("pack", { paths, base: tab().dir, dest: d, password, hideNames }), t("archive.packed", { what }), what, failTitle("pack", paths, what));
        },
      };
      const m = ui.modal;
      invoke("pack_room", { paths, base: tab().dir, dest: m.value }).then((room) => room && ui.modal === m && (m.room = room), () => {});
    },
    user_menu: async () => {
      const tb = tab();
      const e = item(tb);
      const list = await invoke("scripts", { dir: tb.dir, file: e && e.name !== ".." ? e.path : null });
      ui.modal = {
        kind: "menu",
        feature: "user_menu",
        title: t("app.scripts"),
        direct: true,
        filter: "",
        cursor: 0,
        items: list.flatMap((s) =>
          s.user == null && s.path == null
            ? [
                // The scripts folder, made when missing, in the active panel: where scripts go.
                { key: "", label: t("usermenu.scripts_folder"), icon: "\u{f07b}", run: () => invoke("scripts_folder").then((dir) => cd(tab(), dir), (err) => (ui.status = String(err))) },
                { key: s.key, label: s.label, icon: "\u{f067}", run: () => invoke("add_user_command").catch((err) => (ui.status = String(err))) },
              ]
            : [{ key: s.key, label: s.label, icon: s.path ? "\u{f489}" : "\u{f120}", run: () => runScript(s) }],
        ),
      };
    },
    menu: () =>
      (ui.modal = {
        kind: "menu",
        feature: "command_list",
        title: t("menu.commands"),
        direct: false,
        filter: "",
        cursor: 0,
        items: [
          ...previewItems(),
          // Under the group headings of F1; the themes close the last group (App).
          ...ui.cfg.groups.flatMap(([group, names]) =>
            names
              .filter((n) => !["menu", "up", "down"].includes(n) && (n !== "command_line" || ui.cfg.settings.typing === "find"))
              .map((n) => ({ key: ui.cfg.actions[n][1], label: actionLabel(n), group, run: () => ranFromMenu(n) })),
          ),
          ...themeIds().map((id) => ({ key: id === ui.theme ? t("app.current") : "", label: t("app.theme", { name: themeName(id) }), group: ui.cfg.groups.at(-1)?.[0], icon: "\u{f53f}", run: () => setTheme(id, true) })),
        ],
      }),
    // A preview that had the focus keeps its part of F1 while the dialog has the focus.
    help: () => (ui.modal = { kind: "help", preview: ui.preview }),
    features: () => (ui.modal = { kind: "help", tab: "features", filter: "" }),
    full_guide: () => openManual(),
    new_tab: () => addTab(pane()),
    close_tab: () => (pane().tabs.length === 1 ? (ui.status = t("tabs.last")) : closeTab(pane())),
    next_tab: () => cycleTab(1),
    prev_tab: () => cycleTab(-1),
    move_tab_left: () => moveTab(pane(), -1),
    move_tab_right: () => moveTab(pane(), 1),
    move_tab_other: () => moveTabOther(),
    toggle_preview: () => {
      output = null;
      ui.showPreview = !ui.showPreview;
    },
    // The keys to the preview pane (its first part, or the web page in it), and back (#1511).
    focus_preview: async () => {
      const here = () => document.querySelector("aside.preview");
      if (here()?.contains(document.activeElement)) return document.activeElement.blur();
      if (!ui.showPreview) {
        output = null;
        ui.showPreview = true;
      }
      // The first part that takes keys, or a web page: never the pane's own buttons or the notes.
      // A pane just shown has none until its preview opens: up to two seconds, while the cursor
      // stays on the same file.
      const on = item()?.path;
      for (let i = 0; i < 20 && item()?.path === on; i++) {
        await tick();
        const to = here()?.querySelector("[data-index][tabindex='0'], iframe, [data-plugin-page], [data-plugin-again]");
        // A plugin's page has a web view of its own (PluginPage.svelte), which takes the keys there.
        if (to?.dataset.pluginPage) return void invoke("plugin_page_focus", { page: Number(to.dataset.pluginPage), take: true });
        if (to) return void to.focus();
        await new Promise((r) => setTimeout(r, 100));
      }
    },
    toggle_view: () => (tab().view = nextView(tab().view)),
    toggle_sidebar: () => (ui.showSidebar = !ui.showSidebar),
    edit_path: () => panes[ui.dual ? ui.activePane : 0]?.editPath(),
    command_line: () => cmdInput?.focus(),
    folder_sizes: async () => {
      const tb = tab();
      const dirs = tb.marks.count ? await targets(tb) : (await pick(tb, "dirs")).map((e) => e.path);
      // Inside an archive the sizes come with the listing; in cloud storage nothing is measured.
      if (tb.storage) return void (ui.status = t("storage.no_summary"));
      if (!dirs.length || tb.archive) return;
      const odd = dirs.find(isOdd);
      if (odd) return void (ui.status = oddName(basename(odd)));
      ui.status = tn("app.measuring", dirs.length);
      await measureFolders(tb, dirs);
      ui.status = "";
    },
    batch_rename: async () => {
      if (readOnly()) return;
      const t = tab();
      const names = (await pick(t, t.marks.count ? "marked" : "all")).map((e) => e.name);
      if (!names.length) return;
      const odd = names.find(isOdd);
      if (odd) return void (ui.status = oddName(odd));
      ui.modal = { kind: "rename", dir: t.dir, names, pattern: "", replacement: "", ci: false, global: false, whole: false, plan: [], error: "" };
      dialogs.replan();
    },
    replace: () => openReplace(),
    attrs: () => openAttrs(),
    tag: async () => {
      const paths = await targets();
      if (paths.length) ui.modal = { kind: "tag", paths };
    },
    notes: () => {
      output = null;
      ui.showPreview = true;
      notesFocus = true;
    },
    columns: () => columnMenu(),
    duplicates: () => (ui.modal = { kind: "dupes" }),
    settings: () => (ui.modal = { kind: "settings" }),
    pause_reading: () => pauseReading(),
    disk_use: () => (ui.modal = { kind: "settings", section: "disk" }),
    key_test: () => (ui.modal = { kind: "keytest", lines: [], esc: false }),
    suggest_translation: () => invoke("suggest_translation", { language: ui.cfg.language }).catch((err) => (ui.status = String(err))),
    disk_images: async () => {
      try {
        ui.cfg = withChanges(await invoke("save_settings", { changes: { disk_images: true } }));
        ui.status = t("disk_image.turned_on");
      } catch (err) {
        ui.status = String(err);
      }
    },
    back: () => goBack(),
    forward: () => goForward(),
  };

  /** An action chosen in F9 or the action menu: run, and its key named once it has only ever
   *  run from there (`menu::ran`). */
  function ranFromMenu(n) {
    actions[n]?.();
    // Once the action has shown what it shows: the hint only where the status line is free.
    setTimeout(() => invoke("action_ran", { action: n, viaMenu: true, canShow: !ui.status && !ui.modal }).then((h) => h && !ui.status && !ui.modal && (ui.status = h), () => {}), 400);
  }

  /** The actions that fit the marked entries (or the one under the cursor), under the
   *  headings of F1 and F9, each with its key: Enter runs one, Esc closes. */
  async function actionMenu() {
    const groups = await invoke("action_menu", { tab: tab().id, subject: subject(), cursor: subjectCursor() }).catch(() => []);
    const preview = previewItems();
    if (!groups.length && !preview.length) return void (ui.status = t("menu.none"));
    const paths = await targets();
    ui.modal = {
      kind: "menu",
      feature: "action_menu",
      title: t("menu.title", { what: paths.length ? describe(paths) : t("menu.this_folder") }),
      direct: false,
      filter: "",
      cursor: 0,
      items: [...preview, ...groups.flatMap(([group, names]) => names.map((n) => ({ key: ui.cfg.actions[n][1], label: ui.cfg.actions[n][0], group, run: () => ranFromMenu(n) })))],
    };
  }

  /** The buttons of a preview drawn in blocks that has the focus, and its focused text's own
   *  keys, first in the action menu and F9, under "This preview". */
  const previewItems = () => [...(ui.preview?.buttons ?? []), ...(ui.preview?.keys ?? [])].map((b) => ({ key: b.key, label: b.label, group: t("preview.this_preview"), run: b.run }));
  hooks.actionMenu = actionMenu;

  // The hint for what is under the cursor, worked out again when that changes; not while
  // typing, in quick search, a dialog, or with something on the status line.
  let hint = $state(null);
  let hintFor = null;
  let hintSubject = null;
  $effect(() => {
    if (!ready || !ui.cfg.settings.hints) return void (hint = null);
    if (ui.modal || ui.status || ui.cmd || ui.quick !== null) return;
    const s = subject();
    const cursor = subjectCursor();
    // The backend counts a disk image by this setting, so the hint is asked again when it changes.
    const key = JSON.stringify([s, cursor, ui.cfg.settings.disk_images]);
    if (key === hintFor) return;
    hintFor = key;
    // The subject the hint on show was picked for, as the backend counted it.
    const shown = untrack(() => hint?.[0]);
    const last = hintSubject && shown ? [hintSubject, shown] : null;
    invoke("hint", { subject: s, cursor, last }).then(
      ([h, counted]) => key === hintFor && ((hint = h), (hintSubject = counted)),
      // Asked again at the next change, not left with the old hint for good.
      () => key === hintFor && (hintFor = null),
    );
  });

  // What Enter does on the entry under the cursor (`enter::label`): "Enter: Open games".
  let enterLabel = $state("");
  $effect(() => {
    const tb = tab();
    const e = item(tb);
    if (!ready || !e || e.name === "..") return void (enterLabel = "");
    const path = e.path;
    invoke("enter_on", { path, isDir: !!e.is_dir, inside: !!tb.archive }).then(
      (on) => item(tab())?.path === path && (enterLabel = on.label ?? ""),
      () => (enterLabel = ""),
    );
  });

  // ------------------------------------------------------------ keys

  /** When the action menu was opened by a key: the context menu the web view sends after
   *  Shift+F10 or the Menu key must not mark a row as a right-click does. */
  let menuKeyAt = 0;

  function onkeydown(e) {
    if (!ready) return;
    const k = keyString(e);
    // Show keys as they arrive: every key, lone modifiers and dead keys too, is listed, none runs.
    if (ui.modal?.kind === "keytest") return keySeen(e, k);
    if (!k) return;
    if (ui.modal) {
      if (dialogs.handleKey(e, k)) e.preventDefault();
      return;
    }
    // Esc while a command from the command line or F2 runs: it is ended, unless Esc leaves a
    // field or clears what is typed in the command line first.
    if (k === "Esc" && ui.running && !ui.cmd && !e.target.closest?.("textarea, input:not(.cmd)")) {
      e.preventDefault();
      return stopRun();
    }
    // Esc while a fetch or pull contacts the remote: its tool is ended.
    if (k === "Esc" && ui.remote) {
      e.preventDefault();
      return stopRemote();
    }
    // Esc on the progress bar (its Stop has the focus): the file operation stops.
    if (k === "Esc" && e.target.closest?.(".job")) {
      e.preventDefault();
      return stopJob();
    }
    // Typing in notes, the path bar or another field: leave it alone, except that Esc
    // leaves the field and function keys keep working (otherwise F3/F8 seem dead).
    const field = e.target.closest?.("textarea, input:not(.cmd)");
    // The BOM tree, a game's board and its list of games have keys of their own; what they
    // leave (function keys, Tab) still works here, and Esc gives the keys back to the panels
    // (a game's list in the preview pane kept them all: the arrows seemed dead).
    // Delete on a repository in the sidebar takes it out of the list there, never a file.
    if (k === "Delete" && e.target.closest?.(".repo-row")) return;
    const owner = keyOwner(e.target, k);
    if (owner === "panels") return void (e.preventDefault(), e.target.blur?.());
    if (owner === "view") return;
    // Copy/cut/paste, select-all and undo of text in the command line stay native.
    if (["clip_copy", "clip_cut", "paste", "mark_all", "undo"].includes(ui.cfg.keymap[k]) && e.target.closest?.(".cmd") && ui.cmd) return;
    if (field && k === "Esc") return field.blur();
    if (field && !/^F\d+$/.test(k)) return;
    ui.status = "";
    ui.tip = null;
    const plain = [...e.key].length === 1 && !e.ctrlKey && !e.altKey && !e.metaKey;

    // Quick search: Alt+letter starts it, letters extend it.
    if (ui.quick !== null) {
      if (plain || (e.altKey && /^Key[A-Z]$|^Digit/.test(e.code))) {
        ui.quick += plain ? e.key : k.split("+").pop().toLowerCase();
        return quickJump(e);
      }
      if (k === "Backspace") {
        ui.quick = ui.quick.slice(0, -1);
        return e.preventDefault();
      }
      const esc = k === "Esc";
      ui.quick = null;
      if (esc) return e.preventDefault();
    }
    const act = ui.cfg.keymap[k];
    // Typing jumps to names: the command line is open while it has the focus (its own key).
    const jump = ui.cfg.settings.typing === "find";
    const inCmd = !!e.target.closest?.(".cmd");
    if (jump && inCmd && !ui.cmd && act !== "command_line" && (k === "Esc" || act)) cmdInput.blur();
    if (k === "Esc" && jump && inCmd && !ui.cmd) return e.preventDefault();
    if (k === "Esc" && !ui.cmd && ui.showPreview) {
      e.preventDefault();
      output = null;
      ui.showPreview = false;
      return;
    }
    // Pick mode: Esc cancels; Show all has a key of its own (`pick::SHOW_ALL_KEY`).
    if (ui.cfg.pick && k === "Esc" && !ui.cmd) return void (e.preventDefault(), getCurrentWindow().close());
    // Ctrl+PageDown opens the folder under the cursor, also when `--folder` makes Enter choose it.
    if (ui.cfg.pick && k === "Ctrl+PageDown" && !act && item()?.is_dir) return void (e.preventDefault(), openItem(tab(), undefined, true));
    if (ui.cfg.pick?.filter.length && !act && k.toLowerCase() === ui.cfg.pick_key.toLowerCase()) return void (e.preventDefault(), (ui.pickAll = !ui.pickAll));
    if (!act && e.altKey && !e.ctrlKey && /^Key[A-Z]$|^Digit/.test(e.code)) {
      ui.quick = k.split("+").pop().toLowerCase();
      return quickJump(e);
    }
    // While the command line has text, editing keys belong to it.
    if (ui.cmd && (plain || ["Enter", "Backspace", "Delete", "Left", "Right", "Home", "End", "Esc", "Space"].includes(k))) {
      if (k === "Enter") runCmdline();
      else if (k === "Esc") ui.cmd = "";
      else return cmdInput.focus();
      if (jump) cmdInput.blur();
      return e.preventDefault();
    }
    // Thumbnails: arrows move in two dimensions.
    if (tab().view === "grid" && ["Left", "Right", "Up", "Down"].includes(k)) {
      e.preventDefault();
      const cols = Number(document.querySelector(`[data-pane="${ui.activePane}"] .grid`)?.dataset.cols) || 1;
      return move({ Left: -1, Right: 1, Up: -cols, Down: cols }[k]);
    }
    // Miller columns: Left/Right walk the tree.
    if (tab().view === "columns" && (k === "Left" || k === "Right")) {
      e.preventDefault();
      if (k === "Left") return actions.parent();
      const it = item();
      return it?.is_dir && it.name !== ".." && openItem(tab(), undefined, true);
    }
    if (act) {
      e.preventDefault();
      // A held key starts a page's scripts once, not on and off at the key's repeat rate.
      if (act === "page_scripts" && e.repeat) return;
      if (act === "action_menu") menuKeyAt = Date.now();
      invoke("action_ran", { action: act, viaMenu: false, canShow: false }).catch(() => {});
      actions[act]?.();
    } else if (plain && jump && !inCmd) {
      ui.quick = e.key;
      quickJump(e);
    } else if (plain) {
      cmdInput.focus(); // the character lands in the command line
    }
  }

  /** A line for Show keys as they arrive: the key as the web view reports it, as Coxswain reads
   *  it, and the action it runs. Esc twice closes. */
  function keySeen(e, k) {
    e.preventDefault();
    const m = ui.modal;
    if (k === "Esc" && m.esc) return void (ui.modal = null);
    m.esc = k === "Esc";
    const mods = ["ctrlKey", "altKey", "shiftKey", "metaKey"].filter((x) => e[x]).map((x) => x.slice(0, -3)).join("+");
    const act = k && ui.cfg.keymap[k];
    // Written as F1 writes keys: Alt+U.
    const read = k ? `${k.replace(/\+([a-z])$/, (_, c) => "+" + c.toUpperCase())} → ${act ? ui.cfg.actions[act][0] : t("keytest.unbound")}` : t("keytest.unread");
    m.lines = [...m.lines, `key "${e.key}" code ${e.code}${mods ? " " + mods : ""} → ${read}`].slice(-12);
  }

  function quickJump(e) {
    e.preventDefault();
    const t = tab();
    // Answers can come out of order: only the one for what is typed now counts.
    const q = ui.quick;
    invoke("tab_quick", { tab: t.id, query: q }).then((i) => ui.quick === q && i != null && (t.cursor = i), () => {});
  }

  const fkeys = $derived.by(() => {
    if (!ui.cfg) return [];
    return Array.from({ length: 10 }, (_, i) => {
      const act = fkeyAction(ui.cfg.keymap[`F${i + 1}`], ui.cfg.pick, ui.cfg.pick_refused);
      return { n: i + 1, act, label: act ? ui.cfg.actions[act][0] : "" };
    });
  });

  const clamp = (v, lo, hi) => Math.max(lo, Math.min(hi, v));
  /** A preview's window (`blocks`: games, a BOM, provenance), shown, or kept under the Compare of a change it proposed. */
  // The preview may take the window but the sidebar and 320 px for the panes (344 with padding and
  // splitters), so a wide screen can show a page wide; the same room caps the shown width on resize.
  const previewMax = () => Math.max(240, innerWidth - 344 - (ui.showSidebar ? Math.min(ui.sidebarW, innerWidth * 0.24) : 0));
  const previewCap = $derived(`calc(100vw - 344px - ${ui.showSidebar ? `min(${ui.sidebarW}px, 24vw)` : "0px"})`);
  const blocksModal = $derived(ui.modal?.kind === "blocks" ? ui.modal : ui.modal?.back?.kind === "blocks" ? ui.modal.back : null);
</script>

<svelte:window {onkeydown} oncontextmenucapture={(e) => Date.now() - menuKeyAt < 1000 && (e.preventDefault(), e.stopPropagation())} />

{#if ready}
  <div class="app" bind:this={main}>
    <div class="work">
      {#if ui.showSidebar}
        <div class="side" style:width="min({ui.sidebarW}px, 24vw)"><Sidebar /></div>
        <Splitter onmove={(dx) => (ui.sidebarW = clamp(ui.sidebarW + dx, 150, 480))} />
      {/if}
      <div class="panes">
        {#if ui.dual}
          <div class="pane-slot" style:flex-basis="{ui.split}%"><Pane bind:this={panes[0]} index={0} /></div>
          <Splitter onmove={(dx) => (ui.split = clamp(ui.split + (dx / main.clientWidth) * 100, 20, 80))} />
          <div class="pane-slot" style:flex-basis="{100 - ui.split}%"><Pane bind:this={panes[1]} index={1} /></div>
        {:else}
          <div class="pane-slot" style:flex-basis="100%"><Pane bind:this={panes[0]} index={ui.activePane} /></div>
        {/if}
      </div>
      {#if ui.showPreview}
        <Splitter onmove={(dx) => (ui.previewW = clamp(Math.min(ui.previewW, previewMax()) - dx, 240, previewMax()))} />
        <div class="side" style:width="max(240px, min({ui.previewW}px, {previewCap}))">
          <Preview {output} {notesFocus} onnotesfocused={() => (notesFocus = false)} onclearoutput={() => (output = null)} />
        </div>
      {/if}
    </div>

    {#if ui.cfg.pick}<PickBar />{/if}
    <label class="cmdline">
      <span class="prompt">{#if ui.quick !== null}{t("quick_search", { query: ui.quick })}{:else}<bdi dir="ltr">{tab().dir}</bdi> ❯{/if}</span>
      <input class="cmd" dir="auto" bind:this={cmdInput} bind:value={ui.cmd} spellcheck="false" autocomplete="off" placeholder={ui.cfg.settings.typing === "find" && ui.cfg.actions.command_line?.[1] ? t("tui.command_line_key", { key: ui.cfg.actions.command_line?.[1] ?? "" }) : t("app.cmd_placeholder")} aria-label={t("app.cmd_line")} />
      {#if ui.searchable}
        {@const s = ui.searchable}
        <!-- Make PDF searchable under way: which one, for how long, what OCRmyPDF said last. -->
        <span class="status" title={s.line}>{t(s.all > 1 ? "searchable.busy_of" : "searchable.busy", { name: s.name, n: s.at + 1, all: s.all, seconds: Math.round((s.now - s.started) / 1000) })}{s.line ? ` · ${s.line}` : ""}</span>
        <button class="update" title={ui.cfg.actions.searchable_pdf?.[1] ?? ""} disabled={s.stopping} onclick={stopSearchable}>{t("searchable.stop")}</button>
      {/if}
      {#if ui.job}
        {@const j = ui.job}
        <!-- A file operation under way: the item it is on, a bar of how far, and Stop (Esc stops too while it has the focus). -->
        <span class="job">
          <span class="status">{t(j.all > 1 ? "status.busy_of" : "status.busy", { what: j.name, n: j.at + 1, all: j.all })}{j.bytes ? ` · ${j.bytes}` : ""}{j.stopping ? ` · ${t("searchable.stopping")}` : ""}</span>
          <progress max={Math.max(j.all, 1)} value={j.at + (j.part ?? 0)} aria-label={t("status.busy", { what: j.name })}></progress>
          <button class="update" title={t("searchable.stop_key", { key: "Esc" })} disabled={j.stopping} onclick={stopJob}>{t("searchable.stop")}</button>
        </span>
      {/if}
      {#if ui.media}
        {@const s = ui.media}
        <!-- A conversion under way: which file, for how long, how far ffmpeg is or what it said last. -->
        <span class="status" title={s.line}>{t(s.all > 1 ? "media.busy_of" : "media.busy", { name: s.name, n: s.at + 1, all: s.all, seconds: Math.round((s.now - s.started) / 1000) })}{s.line ? ` · ${s.line}` : ""}</span>
        <button class="update" title={ui.cfg.actions[s.action]?.[1] ?? ""} disabled={s.stopping} onclick={stopMedia}>{t("searchable.stop")}</button>
      {/if}
      {#if ui.ebook}
        {@const s = ui.ebook}
        <!-- Convert e-book under way: which one, for how long, what calibre said last. -->
        <span class="status" title={s.line}>{t(s.all > 1 ? "ebook.busy_of" : "ebook.busy", { name: s.name, n: s.at + 1, all: s.all, seconds: Math.round((s.now - s.started) / 1000) })}{s.line ? ` · ${s.line}` : ""}</span>
        <button class="update" disabled={s.stopping} onclick={stopEbook}>{t("searchable.stop")}</button>
      {/if}
      {#if ui.work}
        {@const s = ui.work}
        <!-- Checksums under way: which file of how many, how far. -->
        <span class="status">{s.line || actionLabel(s.action)}{s.stopping ? ` · ${t("media.stopping")}` : ""}</span>
        <button class="update" title={ui.cfg.actions[s.action]?.[1] ?? ""} disabled={s.stopping} onclick={stopWork}>{t("searchable.stop")}</button>
      {/if}
      {#if ui.running}
        <!-- A command from the command line or F2 runs: what, and Stop (Esc). -->
        <span class="status">{t("app.running", { what: ui.running.what })} · {t("searchable.stop_key", { key: "Esc" })}</span>
        <button class="update" title={t("searchable.stop_key", { key: "Esc" })} onclick={stopRun}>{t("searchable.stop")}</button>
      {/if}
      {#if ui.remote}
        {@const s = ui.remote}
        <!-- Fetch or Pull under way: it contacts the remote; the tool's last line, and Stop (Esc). -->
        <span class="status" title={s.line}>{t("remote.busy", { what: actionLabel(s.action) })}{s.line ? ` · ${s.line}` : ""}{s.stopping ? ` · ${t("media.stopping")}` : ""}</span>
        <button class="update" title={t("searchable.stop_key", { key: "Esc" })} disabled={s.stopping} onclick={stopRemote}>{t("searchable.stop")}</button>
      {/if}
      {#if ui.exporting}
        {@const s = ui.exporting}
        <!-- An export under way: which file, for how long, what the program said last. -->
        <span class="status" title={s.line}>{t(s.all > 1 ? "export.busy_of" : "export.busy", { name: s.name, n: s.at + 1, all: s.all, seconds: Math.round((s.now - s.started) / 1000) })}{s.line ? ` · ${s.line}` : ""}</span>
        <button class="update" title={actionLabel(s.action)} disabled={s.stopping} onclick={stopExport}>{t("searchable.stop")}</button>
      {/if}
      {#if ui.viruses}
        {@const v = ui.viruses}
        <!-- Scan for viruses under way: the database's update or how many files are read. -->
        <span class="status" title={v.line}>{v.line}, {Math.round((v.now - v.started) / 1000)} s</span>
        <button class="update" title={ui.cfg.actions.scan_viruses?.[1] ?? ""} disabled={v.stopping} onclick={stopViruses}>{v.stopping ? t("searchable.stopping") : t("searchable.stop")}</button>
      {/if}
      {#if ui.status}<span class="status">{ui.status}</span>{:else if (enterLabel || hint) && !ui.cmd && ui.quick === null && !ui.modal}<span class="status hint">{[enterLabel, hint?.[1]].filter(Boolean).join(" · ")}</span>{/if}
      {#if problem && !update}
        <span class="notice">
          {#if problem.image}
            <span class="status" title={problem.text}>{problem.text}</span>
            <button class="update" disabled={updatingImage} onclick={() => updateImage(problem)}>{updatingImage ? t("common.loading") : t("notice.image_update")}</button>
          {:else}
            <button class="update" title={problem.config_line ? t("config.open_at", { line: problem.config_line }) : undefined} onclick={() => actOn(problem)}>{problem.text}</button>
          {/if}
          <button class="dismiss" title={problem.image ? t("notice.image_not_now") : t("common.close")} aria-label={t("common.close")} onclick={() => dismissNotice(problem)}>×</button>
        </span>
      {/if}
      {#if ui.tip && !update && roomForTip(ui)}
        <span class="notice">
          <button class="update" title={ui.tip.more} onclick={() => (ui.modal = { kind: "settings" })}>{ui.tip.line}</button>
          <button class="dismiss" title={t("common.close")} aria-label={t("common.close")} onclick={() => (ui.tip = null)}>×</button>
        </span>
      {/if}
      <!-- Something new or to turn on: counted here, listed under Settings → What's new. -->
      <button class="gear" title={[t("settings.title"), ui.cfg.actions.settings?.[1], newsCount && t("news.badge_title", { n: newsCount })].filter(Boolean).join(" · ")}
        onclick={() => (ui.modal = { kind: "settings" })}
        >{"\u{f013}"} {t("settings.title")}{#if newsCount}<span class="badge">{newsCount}</span>{/if}</button>
      {#if update}
        <!-- With a package manager, the command upgrades; the page still has the release notes. -->
        <!-- A channel that lags (WinGet, Flathub, Termux, nixpkgs) may not have it yet: the text says so. -->
        <button class="update" title={update[1] ? t("app.update_how", { how: update[1].cmd }) : t("app.update_releases")}
          onclick={() => invoke("open_path", { path: "https://github.com/mwo-dk/coxswain/releases/latest" })}>
          {!update[1] ? t("app.update_available", { version: update[0] })
            : t(update[1].lags ? "status.update_lags" : "status.update", { version: update[0], how: update[1].cmd, channel: update[1].lags })}
        </button>
      {/if}
    </label>
    <nav class="keybar" aria-label={t("app.fkeys")}>
      {#each fkeys as f (f.n)}
        <button disabled={!f.act} title={f.label} onclick={() => f.act && actions[f.act]()}><kbd>F{f.n}</kbd><span>{f.label}</span></button>
      {/each}
    </nav>
  </div>
{:else}
  <div class="loading">{ui.status || t("common.loading")}</div>
{/if}

<Dialogs bind:this={dialogs} />
{#if ui.modal?.kind === "dupes"}<Duplicates />{/if}
{#if ui.modal?.kind === "space"}<Space />{/if}
<!-- A preview's window of its own (games, a BOM, provenance). A games window stays open under
     the difference a change it proposed shows (`back`), so its session hears Save or Discard. -->
{#if blocksModal}{#key `${blocksModal.path}|${blocksModal.file ?? blocksModal.any ?? ""}|${blocksModal.state ?? ""}`}<BlocksWindow path={blocksModal.path} any={blocksModal.any} kind={blocksModal.file} at={blocksModal.state} />{/key}{/if}
{#if ui.modal?.kind === "editor"}{#key ui.modal}<Editor />{/key}{/if}
{#if ui.modal?.kind === "compare"}{#key ui.modal}<Compare />{/key}{/if}
{#if ui.modal?.kind === "settings"}<Settings />{/if}
{#if ui.modal?.kind === "setup"}<SetupSearch />{/if}
{#if ui.modal?.kind === "guide"}<Guide />{/if}
{#if ui.modal?.kind === "manual"}<Manual />{/if}

<style>
  :global(html, body) {
    margin: 0;
    height: 100%;
    overflow: hidden;
    background: var(--sidebar-bg, #18191b);
    color: var(--panel-fg, #ddd);
    font-family: var(--font, system-ui, sans-serif), var(--scripts);
    font-size: var(--font-size, 13px);
    -webkit-font-smoothing: antialiased;
  }
  :global(#app) {
    height: 100%;
  }
  /* A folder row or a sidebar place a drop would go into. */
  :global([data-drop].drop) {
    outline: 2px dashed var(--accent-bg);
    outline-offset: -2px;
  }
  :global(*::-webkit-scrollbar) {
    width: 10px;
    height: 10px;
  }
  :global(*::-webkit-scrollbar-thumb) {
    background: color-mix(in srgb, var(--hidden-fg) 40%, transparent);
    border-radius: var(--r-sm);
    border: 2px solid transparent;
    background-clip: content-box;
  }
  .app {
    display: flex;
    flex-direction: column;
    height: 100%;
  }
  .work {
    flex: 1;
    display: flex;
    min-height: 0;
    overflow: hidden;
    padding: 6px 6px 0;
  }
  .side {
    flex: none;
    min-height: 0;
    border-radius: var(--r);
    overflow: hidden;
  }
  .panes {
    flex: 1;
    display: flex;
    min-width: 0;
  }
  .pane-slot {
    display: flex;
    min-width: 0;
    flex-grow: 0;
    flex-shrink: 1;
  }
  .cmdline {
    display: flex;
    align-items: center;
    gap: 10px;
    margin: 6px 6px 0;
    padding: 0 12px;
    height: 30px;
    border-radius: var(--r);
    background: var(--cmdline-bg);
    color: var(--cmdline-fg);
    font-family: var(--mono-font), var(--scripts);
    font-size: 0.95em;
  }
  .prompt {
    color: var(--hidden-fg);
    max-width: 45%;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .cmd {
    flex: 1;
    font: inherit;
    color: inherit;
    background: transparent;
    border: 0;
    outline: none;
  }
  .cmd::placeholder {
    color: var(--hidden-fg);
    opacity: 0.6;
  }
  .status {
    font-family: var(--font), var(--scripts);
    color: var(--marked-fg);
    white-space: nowrap;
  }
  .status.hint {
    color: var(--hidden-fg);
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .keybar {
    display: grid;
    grid-template-columns: repeat(10, 1fr);
    gap: 4px;
    padding: 6px;
  }
  .keybar button {
    display: flex;
    align-items: center;
    gap: 6px;
    padding: 4px 8px;
    font: inherit;
    font-size: 0.9em;
    color: var(--keybar-label-fg);
    background: var(--keybar-label-bg);
    border: 1px solid var(--border-fg);
    border-radius: var(--r);
    cursor: pointer;
    white-space: nowrap;
    overflow: hidden;
  }
  .keybar button:hover:not(:disabled) {
    border-color: var(--accent-bg);
  }
  .keybar button:disabled {
    opacity: 0.4;
    cursor: default;
  }
  /* A label longer than its tenth of the bar ends in …, whole in the tooltip. */
  .keybar span {
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .keybar kbd {
    font-family: var(--mono-font), var(--scripts);
    font-size: 0.85em;
    color: var(--keybar-num-fg);
  }
  .gear {
    font: inherit;
    font-family: var(--icon-font), var(--font), var(--scripts);
    color: var(--hidden-fg);
    background: none;
    border: 0;
    padding: 0 2px;
    cursor: pointer;
    white-space: nowrap;
  }
  .gear:hover {
    color: var(--cmdline-fg);
  }
  .badge {
    margin-inline-start: 6px;
    padding: 0 6px;
    border-radius: var(--r-pill);
    font-size: 0.85em;
    color: var(--accent-fg);
    background: var(--accent-bg);
  }
  .notice {
    display: inline-flex;
    align-items: center;
    gap: 2px;
  }
  .dismiss {
    font: inherit;
    color: var(--hidden-fg);
    background: none;
    border: 0;
    cursor: pointer;
    padding: 0 4px;
  }
  .update {
    font: inherit;
    font-family: var(--font), var(--scripts);
    color: var(--accent-fg);
    background: var(--accent-bg);
    border: 0;
    border-radius: var(--r-pill);
    padding: 1px 10px;
    cursor: pointer;
    white-space: nowrap;
  }
  .loading {
    display: grid;
    place-items: center;
    height: 100%;
    color: var(--hidden-fg, #888);
  }
</style>
