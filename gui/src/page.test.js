// The documents' viewer (gui/sealed/docs): a file a document names beside it is asked for by its
// path in the document's folder, and nothing outside that folder or on the web is asked for. The
// app checks the same again (sealed.rs, `beside`).
import { test } from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";

// A Windows checkout may have CRLF line ends.
const read = (p) => readFileSync(new URL(p, import.meta.url), "utf8").replaceAll("\r\n", "\n");
const fn = (src, name) => src.slice(src.indexOf(`function ${name}`), src.indexOf("\n}\n", src.indexOf(`function ${name}`)) + 2);
const { local } = await import("data:text/javascript," + encodeURIComponent(`${fn(read("../sealed/docs/docs.js"), "local")}\nexport { local };`));

test("a file beside the document is named by its path in the document's folder", () => {
  assert.equal(local("pictures/a%20b.png?x=1#y", ""), "pictures/a b.png");
  assert.equal(local("./a/../b.png", ""), "b.png");
  assert.equal(local("50%off.png", ""), "50%off.png", "a stray % is part of the name");
  assert.equal(local("../fonts/x.woff", "css/"), "fonts/x.woff", "relative to the style sheet that names it");
  for (const away of ["../secret.png", "css/../../x", "/etc/passwd", "https://example.org/a.png", "//example.org/a.png", "data:image/png;base64,AA", "#top", "mailto:a@b", "C:/x.png", ""]) {
    assert.equal(local(away, ""), null, away);
  }
});

// A file's <style> would restyle the whole window: clean() forbids it unless asked to keep it.
// No DOM here, so DOMPurify is a stand-in that tells what clean() asks of it.
test("sanitized HTML keeps no style sheet", async () => {
  const src = read("./docs-render.js");
  const at = src.indexOf("export const clean");
  const decl = src.slice(at, src.indexOf(";\n", at) + 2).replace(/^export /, "");
  const { clean } = await import("data:text/javascript," + encodeURIComponent(`const DOMPurify = { sanitize: (_, o) => o };\n${decl}\nexport { clean };`));
  assert.deepEqual(clean("<style>body{display:none}</style>").FORBID_TAGS, ["style"]);
  assert.deepEqual(clean("<svg><style></style></svg>", { styles: true }).FORBID_TAGS, []);
  // The guide, where a model's translation shows: no form that could ask for anything.
  for (const tag of ["form", "input", "button", "select", "textarea"])
    assert.ok(clean("<form>", { styles: true, forms: false }).FORBID_TAGS.includes(tag), tag);
});
