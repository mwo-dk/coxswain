// node --test (npm test): which keys a sealed view's page hands to the app (#1570, #1511).
import { test } from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import vm from "node:vm";
import { fromFrame, escKept, frameLeft, frameGuard, leaveFrame, frameStole, reclaim, stealing, STEALS, STEAL_SPAN } from "./frame-keys.js";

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

test("a plugin's page turns inert whenever the focus leaves it, a built-in viewer's never", () => {
  // A click elsewhere and Tab out of the page both leave the frame: the focus goes to another element.
  for (const to of [{ tagName: "BUTTON" }, { tagName: "DIV" }, null]) {
    const frame = { inert: false };
    frameLeft(frame, { target: frame, relatedTarget: to }, false);
    assert.equal(frame.inert, true, JSON.stringify(to));
    const viewer = { inert: false };
    frameLeft(viewer, { target: viewer, relatedTarget: to }, true);
    assert.equal(viewer.inert, false);
  }
  // The box itself losing the focus (into the frame, as Shift+F3 gives it) is not the frame leaving.
  const frame = { inert: false };
  frameLeft(frame, { target: { tagName: "DIV" }, relatedTarget: frame }, false);
  assert.equal(frame.inert, false);
});

test("leaving a plugin's page makes it inert even when no focus event follows", () => {
  const did = [];
  const box = { focus: () => did.push("focus"), blur: () => did.push("blur") };
  const frame = { inert: false };
  leaveFrame(frame, box, false);
  assert.equal(frame.inert, true);
  assert.deepEqual(did, ["focus", "blur"]);
  const viewer = { inert: false };
  leaveFrame(viewer, box, true);
  assert.equal(viewer.inert, false, "a built-in viewer stays as it is");
});

test("a plugin's page is inert whenever it does not hold the focus", () => {
  const frame = { inert: false };
  frameGuard(frame, frame, false);
  assert.equal(frame.inert, false, "it holds the focus");
  for (const other of [{ tagName: "BODY" }, null]) {
    const f = { inert: false };
    frameGuard(f, other, false);
    assert.equal(f.inert, true);
  }
  const viewer = { inert: false };
  frameGuard(viewer, null, true);
  assert.equal(viewer.inert, false);
});

test("a plugin's page that takes the focus by itself is caught, one given the keys is not", () => {
  assert.equal(frameStole({ inert: true }, null, false), false, "it does not hold the focus");
  const asleep = { inert: true };
  assert.equal(frameStole(asleep, asleep, false), true, "inert, yet focused: its own script");
  const woken = { inert: false };
  assert.equal(frameStole(woken, woken, false), false, "a click or the key gave it the keys");
  assert.equal(frameStole(asleep, asleep, true), false, "a built-in viewer");
});

test("the focus a plugin's page took goes back where it was, else to the panels", () => {
  const box = { contains: () => false, focus() {}, blur() {} };
  // It was in a field: the field gets it back.
  {
    const doc = {};
    const frame = { inert: true };
    const field = { isConnected: true, focus: () => (doc.activeElement = field) };
    doc.activeElement = frame;
    assert.equal(reclaim(frame, box, field, false, doc), true, "a steal, counted");
    assert.equal(doc.activeElement, field);
  }
  // That field can no longer take it (hidden, disabled): the frame is left all the same.
  {
    const doc = {};
    const frame = { inert: true };
    const gone = { isConnected: true, focus() {} };
    const left = [];
    const b = { contains: () => false, focus: () => left.push("focus"), blur: () => (left.push("blur"), (doc.activeElement = null)) };
    doc.activeElement = frame;
    reclaim(frame, b, gone, false, doc);
    assert.deepEqual(left, ["focus", "blur"]);
    assert.notEqual(doc.activeElement, frame);
  }
  // The window gets the focus again while the inert page holds it: taken back too.
  {
    const doc = {};
    const frame = { inert: true };
    const b = { contains: () => false, focus() {}, blur: () => (doc.activeElement = null) };
    doc.activeElement = frame;
    reclaim(frame, b, null, false, doc);
    assert.equal(doc.activeElement, null);
  }
  // A page given the keys keeps them; a built-in viewer is never touched.
  for (const [frame, trusted] of [[{ inert: false }, false], [{ inert: true }, true]]) {
    const doc = {};
    doc.activeElement = frame;
    assert.equal(reclaim(frame, box, null, trusted, doc), false, "no steal");
    assert.equal(doc.activeElement, frame);
  }
});

test("a page that keeps taking the focus is closed after a few steals close together", () => {
  let times = [];
  for (let i = 1; i < STEALS; i++) times = stealing(times, i * 100);
  assert.equal(times.length, STEALS - 1, "not yet");
  assert.equal(stealing(times, STEALS * 100).length, STEALS, "one more closes it");
  // Steals far apart never add up.
  times = [];
  for (let i = 0; i < 10; i++) times = stealing(times, i * STEAL_SPAN);
  assert.equal(times.length, 1);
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

test("only a built-in viewer keeps the keys for an Esc its page used", () => {
  const e = { key: "Escape" };
  assert.equal(escKept(e, true, true), true);
  assert.equal(escKept(e, false, true), false);
  assert.equal(escKept(e, true, false), false, "a plugin's Esc always gives the keys back");
  assert.equal(escKept(e, "yes", true), false);
  assert.equal(escKept({ key: "F3" }, true, true), false);
});
