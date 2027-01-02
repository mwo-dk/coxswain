// Builds gui/public/vendor/drawio/viewer-static.min.js (docs/reference/security.md):
//   node gui/drawio/build.mjs            (from the repository, after `npm ci` in gui)
// It downloads the viewer of a pinned draw.io release, checks its SHA-256, and puts the app's own
// DOMPurify (the version in package-lock.json) in place of the one draw.io built in, so that a
// fix in DOMPurify reaches both. draw.io's build holds DOMPurify's minified file as it is, from its
// licence line to its source map line: that stretch is replaced, whole, by the same file of the
// other version. Nothing else changes but a first line that says so. Run it again after an update
// of dompurify (src/drawio.test.js fails until then) or of VERSION.

import { createHash } from "node:crypto";
import { execFileSync } from "node:child_process";
import { readFileSync, writeFileSync } from "node:fs";

const VERSION = "32.0.2";
const SHA256 = "32c73b8e42e784d0ace7d59754cbea6c2a78a0f506d390e2a3870546b9242f7c";
const URL_ = `https://raw.githubusercontent.com/jgraph/drawio/v${VERSION}/src/main/webapp/js/viewer-static.min.js`;
// The DOMPurify in that viewer: its stretch has the SHA-256 of npm's dist/purify.min.js.
const THEIRS = { version: "3.4.16", sha256: "2c90a9b46d6463f26038a29b686e82bc91de01fdac9d5229e7cfe3b360134ea2" };

const sha256 = (s) => createHash("sha256").update(s).digest("hex");
const expect = (what, got, want) => {
  if (got !== want) throw new Error(`${what}: SHA-256 ${got}, expected ${want}`);
};
const LAST = "//# sourceMappingURL=purify.min.js.map";

const viewer = execFileSync("curl", ["-sSfL", URL_], { maxBuffer: 1 << 26 }).toString();
expect(`draw.io v${VERSION}`, sha256(viewer), SHA256);
const start = viewer.indexOf("/*! @license DOMPurify ");
const end = viewer.indexOf(LAST, start) + LAST.length;
expect(`its DOMPurify ${THEIRS.version}`, sha256(viewer.slice(start, end)), THEIRS.sha256);

const ours = readFileSync(new URL("../node_modules/dompurify/dist/purify.min.js", import.meta.url), "utf8").trimEnd();
const { version } = JSON.parse(readFileSync(new URL("../node_modules/dompurify/package.json", import.meta.url), "utf8"));
if (!ours.startsWith(`/*! @license DOMPurify ${version} `) || !ours.endsWith(LAST)) throw new Error("dompurify's purify.min.js has another shape: look at it first");
const note = `/* Changed for Coxswain: draw.io v${VERSION} with DOMPurify ${version} in place of ${THEIRS.version} (gui/drawio/build.mjs). */\n`;
writeFileSync(new URL("../public/vendor/drawio/viewer-static.min.js", import.meta.url), note + viewer.slice(0, start) + ours + viewer.slice(end));
console.log(`viewer-static.min.js: draw.io v${VERSION}, DOMPurify ${version}`);
