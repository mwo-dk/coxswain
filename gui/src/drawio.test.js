// draw.io's viewer cleans its labels with the DOMPurify the app itself uses: an update of the
// package that leaves the copy inside the viewer behind fails here (gui/drawio/build.mjs).
import test from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";

const read = (p) => readFileSync(new URL(p, import.meta.url), "utf8").replaceAll("\r\n", "\n");

test("draw.io's viewer holds the app's DOMPurify, and no other", () => {
  const viewer = read("../public/vendor/drawio/viewer-static.min.js");
  const ours = read("../node_modules/dompurify/dist/purify.min.js").trimEnd();
  assert.ok(viewer.includes(ours), "an old DOMPurify in draw.io's viewer: run node gui/drawio/build.mjs");
  assert.equal(viewer.split("@license DOMPurify").length, 2);
});
