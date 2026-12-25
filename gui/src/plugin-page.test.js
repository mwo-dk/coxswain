import { test } from "node:test";
import assert from "node:assert/strict";
import { overlaid, kept } from "./plugin-page.js";

const doc = (hits, popover = false) => ({
  querySelector: (q) => {
    if (q === ":popover-open") {
      if (popover === "unknown") throw new SyntaxError("not a selector here");
      return popover ? {} : null;
    }
    return hits ? {} : null;
  },
});

test("the page hides while the app has a menu, a dialog or a popover open", () => {
  assert.equal(overlaid({ kind: "menu" }, doc(false)), true, "the action menu, Settings, any modal");
  assert.equal(overlaid(null, doc(true)), true, "a preview's question menu or link box");
  assert.equal(overlaid(null, doc(false, true)), true, "a popover");
  assert.equal(overlaid(null, doc(false)), false, "nothing open");
  assert.equal(overlaid(null, doc(false, "unknown")), false, "an engine without popovers");
});

test("a page shown after its place went is stopped at once", () => {
  const stopped = [];
  assert.equal(kept(7, () => false, (p) => stopped.push(p)), 7);
  assert.deepEqual(stopped, []);
  assert.equal(kept(8, () => true, (p) => stopped.push(p)), 0);
  assert.deepEqual(stopped, [8]);
});
