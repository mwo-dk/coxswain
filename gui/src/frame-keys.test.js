// node --test (npm test): which keys a sealed view's page hands to the app (#1570, #1511).
import { test } from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import vm from "node:vm";
import { fromFrame, escKept, leaveFrame } from "./frame-keys.js";

/** gui/sealed/keys.js run in a window of its own: its listener, and what it posts. */
function frame() {
  const sent = [];
  let listener = null;
  // The page's own listeners run between the keydown and the timer: `page` stands for them.
  const page = { changed: false, prevent: false };
  let event = null;
  class MutationObserver {
    observe() {}
    disconnect() {}
    takeRecords = () => (page.changed ? [{}] : []);
  }
  const setTimeout = (f) => {
    if (page.prevent) event.defaultPrevented = true;
    f();
  };
  const win = { parent: { postMessage: (m, to) => sent.push([m, to]) }, addEventListener: (type, f, capture) => type === "keydown" && capture === true && (listener = (e) => f((event = e))), document: {}, MutationObserver, setTimeout };
  vm.runInNewContext(readFileSync(new URL("../sealed/keys.js", import.meta.url), "utf8"), win);
  return { sent, listener, page };
}
const { sent, listener, page } = frame();
/** What keys.js posts for `e`, and whether it kept the key from the page. */
function appKey(e) {
  sent.length = 0;
  let stopped = false;
  listener({ defaultPrevented: false, ...e, preventDefault() {}, stopImmediatePropagation: () => (stopped = true) });
  // Esc goes to the page first; the others are kept from it.
  assert.equal(stopped, sent.length === 1 && e.key !== "Escape", "a key sent is kept from the page");
  // As a message carries it: a copy, in this realm.
  return sent.length ? (assert.equal(sent[0][1], "*"), JSON.parse(JSON.stringify(sent[0][0])).sealedKey) : null;
}

const press = (key, more = {}) => ({ key, code: key, ctrlKey: false, shiftKey: false, altKey: false, metaKey: false, isComposing: false, isTrusted: true, repeat: false, ...more });

test("Esc, the function keys, the menu key and Ctrl+Tab are the app's", () => {
  for (const k of ["Escape", "F1", "F3", "F9", "F10", "F12", "ContextMenu"]) assert.equal(appKey(press(k)).key, k);
  assert.deepEqual(appKey(press("F10", { shiftKey: true })), { key: "F10", code: "F10", repeat: false, ctrlKey: false, shiftKey: true, altKey: false, metaKey: false });
  assert.equal(appKey(press("F8", { repeat: true })).repeat, true);
  assert.equal(appKey(press("Tab", { ctrlKey: true })).key, "Tab");
  assert.equal(appKey(press("Tab", { ctrlKey: true, shiftKey: true })).shiftKey, true);
});

test("scrolling keys, Tab and typing stay in the frame", () => {
  for (const k of ["ArrowDown", "ArrowUp", "ArrowLeft", "ArrowRight", " ", "PageDown", "PageUp", "Home", "End", "Tab", "Enter", "a", "F13", "F0"]) assert.equal(appKey(press(k)), null, k);
  assert.equal(appKey(press("Tab", { shiftKey: true })), null);
  assert.equal(appKey(press("c", { ctrlKey: true })), null);
  assert.equal(appKey(press("Escape", { isComposing: true })), null);
  // A key the page's own script made up is never the app's.
  assert.equal(appKey(press("F8", { isTrusted: false })), null);
});

test("the page takes only what appKey sends, every flag a real true", () => {
  for (const k of ["Escape", "F1", "F12", "ContextMenu"]) assert.equal(fromFrame(appKey(press(k))).key, k);
  assert.deepEqual(fromFrame(appKey(press("F5", { altKey: true }))), { key: "F5", code: "F5", repeat: false, ctrlKey: false, shiftKey: false, altKey: true, metaKey: false, bubbles: true, cancelable: true });
  assert.equal(fromFrame(appKey(press("F8", { repeat: true }))).repeat, true);
  assert.equal(fromFrame({ key: "F8", repeat: "yes" }).repeat, false);
  for (const bad of [null, "F1", 1, {}, { key: 1 }, { key: "Enter" }, { key: "Delete" }, { key: "ArrowDown" }, { key: "Tab" }, { key: "Tab", ctrlKey: "yes" }, { key: "f1" }, { key: "F1 " }]) assert.equal(fromFrame(bad), null, JSON.stringify(bad));
  assert.equal(fromFrame({ key: "F1", shiftKey: 1, code: "<b>" }).shiftKey, false);
  assert.equal(fromFrame({ key: "F1", code: "<b>" }).code, "");
});

test("leaving a frame puts the focus on its box, then out of it", () => {
  const did = [];
  leaveFrame({ focus: () => did.push("focus"), blur: () => did.push("blur") });
  assert.deepEqual(did, ["focus", "blur"]);
  leaveFrame(null);
});

/** What keys.js says about an Esc after the page has had it. */
function esc(changed, prevent) {
  Object.assign(page, { changed, prevent });
  appKey(press("Escape"));
  Object.assign(page, { changed: false, prevent: false });
  return sent[0][0].handled;
}

test("Esc goes to the page first; one it used is said so, and a second in a row is not", () => {
  appKey(press("a"));
  assert.equal(esc(false, false), false, "nothing happened in the page");
  assert.equal(esc(true, false), true, "the page closed its find bar");
  assert.equal(esc(true, false), false, "a second Esc in a row gives the keys back");
  assert.equal(esc(false, true), true, "after one given back, the page may use the next");
  appKey(press("x"));
  assert.equal(esc(false, true), true, "after another key, the page may use the next");
});

test("a built-in viewer keeps the keys only for an Esc its page used", () => {
  const e = { key: "Escape" };
  assert.equal(escKept(e, true), true);
  assert.equal(escKept(e, false), false);
  assert.equal(escKept(e, "yes"), false);
  assert.equal(escKept({ key: "F3" }, true), false);
});

test("a page with no frame above it hands what it posts to its view's handler, nothing made up", () => {
  const handed = [];
  let listener = null;
  const win = { addEventListener: (type, f, capture) => type === "message" && capture === true && (listener = f), document: {}, JSON, setTimeout };
  Object.assign(win, { self: win, top: win, parent: win, webkit: { messageHandlers: { coxswain: { postMessage: (m) => handed.push(m) } } } });
  const ctx = vm.createContext(win);
  vm.runInContext(readFileSync(new URL("../sealed/keys.js", import.meta.url), "utf8"), ctx);
  // The page's window as its script sees it.
  const me = vm.runInContext("self", ctx);
  listener({ isTrusted: true, source: me, data: { message: "hi" } });
  listener({ isTrusted: false, source: me, data: { message: "made up" } });
  listener({ isTrusted: true, source: {}, data: { message: "another window's" } });
  const loop = {};
  loop.self = loop;
  listener({ isTrusted: true, source: me, data: loop });
  assert.deepEqual(handed, ['{"message":"hi"}']);
  // In a frame, or with no handler: nothing is listened to.
  for (const w of [{ top: {}, webkit: win.webkit }, { top: null }]) {
    let heard = false;
    Object.assign(w, { self: w, addEventListener: (type) => type === "message" && (heard = true), document: {}, JSON, setTimeout, parent: {} });
    if (w.top === null) w.top = w;
    vm.runInNewContext(readFileSync(new URL("../sealed/keys.js", import.meta.url), "utf8"), w);
    assert.equal(heard, false);
  }
});
