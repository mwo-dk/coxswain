// A plugin's page in a web view of its own (PluginPage.svelte, gui/src-tauri/src/plugin_page.rs):
// the choices that keep it under the app's menus and dialogs and never leave one behind.

/** What lies over the preview pane while it is open: the app's menus and dialogs (all of them
 *  `ui.modal`), a menu or dialog of a preview (a question's menu, a link's box), a popover. */
const OVER = '[role="menu"], [role="dialog"], [role="alertdialog"], dialog[open]';

/** Whether a menu, dialog or popover of the app's page is open (`modal`: `ui.modal`), so the
 *  page's view, which is drawn above the app's page, hides: said by the state, not by what lies
 *  over the page's place (PluginPage.svelte samples that too, as a second guard). */
export function overlaid(modal, doc) {
  if (modal) return true;
  if (doc.querySelector(OVER)) return true;
  try {
    return !!doc.querySelector(":popover-open");
  } catch {
    // An engine that does not know popovers has none open.
    return false;
  }
}

/** The page `page` that `plugin_page_show` gave, kept only while its place is still there: one
 *  that came after the place went (`gone()`) is stopped at once (`stop`), so none is left over
 *  the app. 0 then. */
export function kept(page, gone, stop) {
  if (!gone()) return page;
  stop(page);
  return 0;
}
