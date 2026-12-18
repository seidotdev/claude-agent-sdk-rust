#!/usr/bin/env node
// Checks the TS functions and constant tables that src/alpha ports by hand
// against parity/ported_sources.json, so a sync notices when the logic
// behind a hand port changes even though sdk.d.ts does not.
//
// Each entry names a top-level declaration of the bundle's `core*.mjs`
// chunks by its `anchor`: parts that together fit no other declaration.
// Minified names change between builds, so a part is a string literal or an
// identifier-free piece of code in its source, or {"ref": <label>}, another
// entry's declaration that it uses. Its `fingerprint` is that declaration's
// syntax with every bound identifier renamed in order of appearance (global
// names such as `process` kept). A declaration's own fingerprint does not
// cover the functions it calls: each ported callee has its own entry.
// `label` is the TS name the src/alpha comments cite (0.3.350 names where
// a comment predates 0.3.352), `rust` the items that port it, `ts` its name
// in the build the fingerprint was taken from.
//
// Usage:
//   ACORN=<acorn.mjs> node parity/check_ported_sources.mjs <package-dir> [--update]
// Exit 0: every entry found once with its fingerprint. Exit 3: the entries
// that changed, are missing or are ambiguous, listed. `--update` writes the
// found entries' new fingerprints (and `ts`, their current names) back.
import { readFileSync, writeFileSync } from "node:fs";
import { bindings, fingerprint, loadModules } from "./bundle.mjs";

const args = process.argv.slice(2);
const update = args.includes("--update");
const dir = args.find((a) => a !== "--update");
if (!dir) {
  console.error("usage: check_ported_sources.mjs <package-dir> [--update]");
  process.exit(1);
}
const baselineUrl = new URL("./ported_sources.json", import.meta.url);
const baseline = JSON.parse(readFileSync(baselineUrl, "utf8"));

const modules = loadModules(dir);
const decls = [];
const byName = new Map(); // "file:name" -> declaration
for (const mod of modules.values())
  for (const [name, node] of mod.decls)
    if (node) {
      const d = { mod, name, node, source: mod.source.slice(node.start, node.end), names: new Set() };
      decls.push(d);
      byName.set(`${mod.file}:${name}`, d);
    }

// Fingerprint, and the module-level names the declaration uses.
for (const d of decls) {
  const locals = bindings(d.node);
  const renamed = new Map();
  d.fingerprint = fingerprint(d.node, (name) => {
    if (!locals.has(name) && !d.mod.decls.has(name) && !d.mod.imports.has(name) && !d.mod.zod.has(name)) return name;
    if (!locals.has(name)) d.names.add(name);
    if (!renamed.has(name)) renamed.set(name, `v${renamed.size}`);
    return renamed.get(name);
  });
}

function declOf(mod, name, hops = 0) {
  if (mod.decls.has(name)) return byName.get(`${mod.file}:${name}`);
  const imp = mod.imports.get(name);
  const target = imp && modules.get(imp.from);
  return target && hops < 8 ? declOf(target, target.exports.get(imp.name) ?? imp.name, hops + 1) : undefined;
}
const refs = (d) => (d.refs ??= new Set([...d.names].map((n) => declOf(d.mod, n)).filter(Boolean)));

// The declarations an anchor finds. A string part must occur in the
// source; a {"ref": label} part, for glue code with no string of its own,
// must be a declaration it uses: the one entry `label` finds. One whose
// whole source is an anchor string beats those that merely contain it (a
// small literal table also appears inline in functions); identical
// declarations count once.
const byLabel = new Map(baseline.entries.map((e) => [e.label, e]));
const memo = new Map();
function find(anchor) {
  const parts = anchor.map((a) => (typeof a === "string" ? a : target(a.ref)));
  if (parts.includes(null)) return [];
  let found = decls.filter((d) => parts.every((a) => (typeof a === "string" ? d.source.includes(a) : refs(d).has(a))));
  const exact = found.filter((d) => parts.includes(d.source));
  if (exact.length) found = exact;
  return [...new Map(found.map((d) => [d.fingerprint, d])).values()];
}
function target(label) {
  if (!memo.has(label)) {
    memo.set(label, null);
    const found = byLabel.has(label) ? find(byLabel.get(label).anchor) : [];
    memo.set(label, found.length === 1 ? found[0] : null);
  }
  return memo.get(label);
}

const problems = [];
for (const entry of baseline.entries) {
  const found = find(entry.anchor);
  const where = found.map((d) => `${d.mod.file}:${d.name}`).join(", ");
  if (found.length === 0) problems.push(`missing    ${entry.label} (${entry.rust})`);
  else if (found.length > 1) problems.push(`ambiguous  ${entry.label} (${entry.rust}): ${where}`);
  else {
    const fp = found[0].fingerprint;
    if (fp !== entry.fingerprint) problems.push(`changed    ${entry.label} (${entry.rust}): now ${where}`);
    if (update) Object.assign(entry, { ts: found[0].name, fingerprint: fp });
  }
}
if (update) {
  baseline.generatedFrom = "@anthropic-ai/claude-agent-sdk " + JSON.parse(readFileSync(`${dir}/package.json`, "utf8")).version;
  writeFileSync(baselineUrl, JSON.stringify(baseline, null, 1) + "\n");
}
for (const p of problems) console.log(p);
const left = update ? problems.filter((p) => !p.startsWith("changed")) : problems;
console.log(`${baseline.entries.length - problems.length}/${baseline.entries.length} entries unchanged`);
process.exit(left.length ? 3 : 0);
