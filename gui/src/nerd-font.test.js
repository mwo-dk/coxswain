// node --test (npm test): the embedded icon font is the one pinned in tools/bom/licenses.toml
// (Nerd Fonts v3.5.1, NerdFontsSymbolsOnly.zip), unmodified.
import { test } from "node:test";
import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { readFileSync } from "node:fs";

const SHA256 = readFileSync(new URL("../../tools/bom/licenses.toml", import.meta.url), "utf8").match(/unmodified \(SHA-256 ([0-9a-f]{64})/)[1];

test("the embedded Symbols Nerd Font Mono is the pinned file", () => {
  const file = readFileSync(new URL("../public/vendor/nerd-font/SymbolsNerdFontMono-Regular.ttf", import.meta.url));
  assert.equal(createHash("sha256").update(file).digest("hex"), SHA256);
});

test("the licence text names each icon set's own copyright holder, and no other package's", () => {
  const text = readFileSync(new URL("../../tools/bom/licenses/nerd-font.md", import.meta.url), "utf8");
  for (const holder of ["2015 konpa", "2017 André Luiz Gava", "2023 GitHub Inc.", "2014 Jesse Weed", "2013 Kim Silkebækken", "2016 Ryan L McIntyre", "2013 Joe Loughry", "2018 Source Foundry Authors", "2021, Gabriele Lana", "2023 Fonticons, Inc."]) assert.ok(text.includes(holder), holder);
  assert.ok(!text.includes("A11yance"));
});
