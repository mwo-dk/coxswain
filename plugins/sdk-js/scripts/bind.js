// `npm run bind`: makes the package's copies of the contract from Coxswain's own, so the two cannot
// drift apart (CI runs it and fails on a difference):
//
// - wit/preview.wit, a copy of crates/coxswain-core/wit/preview.wit, which a plugin's build hands
//   to `jco componentize`;
// - types/, the contract's TypeScript types, generated from it by `jco guest-types`;
// - src/limits.js, the limits the host checks, from crates/coxswain-core/src/plugins/limits.rs.
import { execSync } from "node:child_process";
import { copyFileSync, mkdirSync, readFileSync, renameSync, rmSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const here = join(dirname(fileURLToPath(import.meta.url)), "..");
const core = join(here, "../../crates/coxswain-core");

mkdirSync(join(here, "wit"), { recursive: true });
copyFileSync(join(core, "wit/preview.wit"), join(here, "wit/preview.wit"));

// `jco` from node_modules/.bin, which `npm run` puts on PATH.
rmSync(join(here, "types"), { recursive: true, force: true });
// The world every plugin exports (the file also holds `switcher`, with the optional `switching`),
// its types under the file's own name.
execSync("jco guest-types wit/preview.wit --world-name previewer -o types -q", { cwd: here, stdio: "inherit" });
renameSync(join(here, "types/previewer.d.ts"), join(here, "types/preview.d.ts"));

// Each `pub const NAME: type = value;` with the `///` lines above it. A value is a number, or a
// product of numbers and earlier constants.
const rs = readFileSync(join(core, "src/plugins/limits.rs"), "utf8");
const values = {};
let out = "// Made by `npm run bind` from Coxswain's crates/coxswain-core/src/plugins/limits.rs: do not edit.\n// The contract's limits, as the host checks them (UTF-8 bytes for texts).\n";
let doc = [];
for (const line of rs.split("\n")) {
  const d = line.match(/^\s*\/\/\/ ?(.*)$/);
  if (d) {
    doc.push(d[1]);
    continue;
  }
  const c = line.match(/^pub const (\w+): \w+ = ([\w\s*]+);$/);
  if (c) {
    const value = c[2].split("*").reduce((n, f) => {
      const t = f.trim().replaceAll("_", "");
      const v = /^\d+$/.test(t) ? Number(t) : values[t];
      if (v === undefined) throw new Error(`limits.rs: ${c[1]} uses ${t}, not a number or an earlier constant`);
      return n * v;
    }, 1);
    values[c[1]] = value;
    if (doc.length) out += `/** ${doc.join(" ")} */\n`;
    out += `export const ${c[1]} = ${value};\n`;
  }
  doc = [];
}
if (!values.MAX_READ || !values.MAX_NAME) throw new Error("limits.rs: no limits found");
writeFileSync(join(here, "src/limits.js"), out);
