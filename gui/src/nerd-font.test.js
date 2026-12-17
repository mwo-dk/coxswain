// node --test (npm test): the embedded icon font is the one pinned in tools/bom/licenses.toml
// (Nerd Fonts v3.5.1, NerdFontsSymbolsOnly.zip), unmodified.
import { test } from "node:test";
import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { readFileSync } from "node:fs";

const SHA256 = "fe471e538392f51910faab985fa8e192a39dd3426125edd15b71b3680df0e749";

test("the embedded Symbols Nerd Font Mono is the pinned file", () => {
  const file = readFileSync(new URL("../public/vendor/nerd-font/SymbolsNerdFontMono-Regular.ttf", import.meta.url));
  assert.equal(createHash("sha256").update(file).digest("hex"), SHA256);
});
