#!/usr/bin/env node
// Static extractor: reads the settings schema (the zod builder the CLI
// engine calls `settingsSchema`, the function whose object holds
// `apiKeyHelper` and `permissions`) out of the TS SDK bundle and writes
// it as JSON for src/alpha/schema.rs.
//
// It never runs the bundle: it parses every `core*.mjs` with acorn and
// folds the zod builder calls with a small evaluator of its own (constants,
// arrow functions, object/array literals, member access, a few loops).
// A function literal handed to zod (preprocess, transform, refine, check,
// superRefine, catch) becomes {"fn": <name>}: the name comes from the
// FUNCTIONS table below, keyed by a fingerprint of the function's source
// with identifiers renamed in order of appearance. A function that is not
// in the table is written as "unported:<fingerprint>"; schema.rs accepts the
// value unchanged there, and the script exits 2 so a sync notices.
//
// Usage:
//   d=$(mktemp -d); npm install --prefix "$d" acorn
//   ACORN="$d/node_modules/acorn/dist/acorn.mjs" \
//     node parity/extract_settings_schema.mjs <unpacked-package-dir> \
//     > src/alpha/settings_schema.json
import { readFileSync, readdirSync } from "node:fs";
import { createHash } from "node:crypto";
import { join } from "node:path";

const acorn = await import(process.env.ACORN ?? "acorn");
const dir = process.argv[2];
if (!dir) {
  console.error("usage: extract_settings_schema.mjs <package-dir>");
  process.exit(1);
}

// Fingerprint -> builtin name implemented in src/alpha/schema.rs.
const FUNCTIONS = JSON.parse(
  readFileSync(new URL("./settings_schema_functions.json", import.meta.url)),
);

const UNDEF = { kind: "undefined" };
class Opaque extends Error {}
const opaque = (why) => {
  throw new Opaque(why);
};

// ---- modules -------------------------------------------------------------
const modules = new Map();
for (const file of readdirSync(dir).filter((f) => /^core.*\.mjs$/.test(f))) {
  const source = readFileSync(join(dir, file), "utf8");
  const ast = acorn.parse(source, { ecmaVersion: "latest", sourceType: "module" });
  const mod = { file, source, decls: new Map(), imports: new Map(), exports: new Map(), zod: new Set(), cache: new Map() };
  for (const node of ast.body) {
    if (node.type === "ImportDeclaration") {
      for (const s of node.specifiers) {
        if (s.type === "ImportNamespaceSpecifier" && /^zod\/v4/.test(node.source.value)) mod.zod.add(s.local.name);
        else if (s.type === "ImportSpecifier")
          mod.imports.set(s.local.name, { from: node.source.value.replace(/^\.\//, ""), name: s.imported.name });
        else if (s.type === "ImportNamespaceSpecifier") mod.imports.set(s.local.name, { from: node.source.value, name: "*" });
      }
    } else if (node.type === "FunctionDeclaration") mod.decls.set(node.id.name, node);
    else if (node.type === "VariableDeclaration") {
      for (const d of node.declarations) if (d.id.type === "Identifier") mod.decls.set(d.id.name, d.init);
    } else if (node.type === "ClassDeclaration") mod.decls.set(node.id.name, node);
    else if (node.type === "ExportNamedDeclaration") {
      for (const s of node.specifiers) mod.exports.set(s.exported.name, s.local.name);
    }
  }
  modules.set(file, mod);
}

// ---- values --------------------------------------------------------------
// JS values are plain JS values (UNDEF for undefined); functions are
// {kind:"closure"}; zod schemas are {kind:"zod", node}; the zod namespace is
// {kind:"zodns"}.
const Z = (node) => ({ kind: "zod", node });
const isZod = (v) => v && v.kind === "zod";

// Fingerprint of a function literal: its syntax with local names renamed in
// order of appearance, property names kept, and each free name replaced by
// what it stands for (a module constant's value, a module function's own
// fingerprint, a closure's fingerprint), so a change to any of them makes a
// new fingerprint. Constants from enclosing builder calls (such as an OS
// name) are not part of it: they are passed to the builtin as `args`.
function bindings(node, out = new Set()) {
  const addPattern = (p) => {
    if (!p) return;
    if (p.type === "Identifier") out.add(p.name);
    else if (p.type === "ObjectPattern") p.properties.forEach((q) => addPattern(q.type === "RestElement" ? q.argument : q.value));
    else if (p.type === "ArrayPattern") p.elements.forEach(addPattern);
    else if (p.type === "AssignmentPattern") addPattern(p.left);
    else if (p.type === "RestElement") addPattern(p.argument);
  };
  const walk = (n) => {
    if (!n || typeof n !== "object") return;
    if (Array.isArray(n)) return n.forEach(walk);
    if (n.params) n.params.forEach(addPattern);
    if (n.type === "VariableDeclarator") addPattern(n.id);
    if ((n.type === "FunctionDeclaration" || n.type === "FunctionExpression") && n.id) out.add(n.id.name);
    if (n.type === "CatchClause") addPattern(n.param);
    for (const key of Object.keys(n)) if (!["start", "end"].includes(key)) walk(n[key]);
  };
  walk(node);
  return out;
}

const fingerprints = new Map();
function fingerprintText(fnNode, env, mod, captures, depth = 0) {
  const locals = bindings(fnNode);
  const names = new Map();
  let text = "";
  const free = (name) => {
    for (let e = env; e && e.vars; e = e.parent) {
      if (!e.vars.has(name)) continue;
      const v = e.vars.get(name);
      if (v && v.kind === "closure") return `closure(${fingerprintText(v.node, v.env, v.mod, null, depth + 1)})`;
      if (captures) {
        if (!captures.has(name)) captures.set(name, `c${captures.size}`);
        return captures.get(name);
      }
      return `captured`;
    }
    if (depth > 6) return `deep:${name}`;
    let v;
    try {
      v = topLevel(mod, name);
    } catch {
      return "unknown";
    }
    if (v && v.kind === "closure") {
      if (!fingerprints.has(v.node)) {
        fingerprints.set(v.node, "recursive");
        fingerprints.set(v.node, fingerprintText(v.node, v.env, v.mod, null, depth + 1));
      }
      return `fn(${fingerprints.get(v.node)})`;
    }
    if (v && v.kind === "lazy") return "lazy";
    if (v && v.kind) return v.kind === "regex" ? `/${v.source}/${v.flags}` : v.kind === "set" ? JSON.stringify(v.values) : v.kind;
    return JSON.stringify(v === UNDEF ? null : v) ?? "?";
  };
  const walk = (n, parent, key) => {
    if (!n || typeof n !== "object") return;
    if (Array.isArray(n)) return n.forEach((c) => walk(c, parent, key));
    if (n.type === "Identifier") {
      const isProperty =
        (parent?.type === "MemberExpression" && key === "property" && !parent.computed) ||
        (parent?.type === "Property" && key === "key" && !parent.computed);
      if (isProperty) text += `.${n.name} `;
      else if (locals.has(n.name)) {
        if (!names.has(n.name)) names.set(n.name, `v${names.size}`);
        text += names.get(n.name) + " ";
      } else text += free(n.name) + " ";
      return;
    }
    text += n.type + (n.operator ?? "") + (n.type === "Literal" ? JSON.stringify(n.regex ?? n.value) : "") + (n.computed ? "[]" : "") + " ";
    if (n.type === "TemplateElement") text += JSON.stringify(n.value.cooked) + " ";
    for (const k of Object.keys(n)) {
      if (["type", "start", "end", "raw", "operator", "regex", "value", "computed"].includes(k)) continue;
      walk(n[k], n, k);
    }
  };
  walk(fnNode, null, null);
  return createHash("sha256").update(text).digest("hex").slice(0, 16);
}

const unported = new Map();
function fnRef(closure, role) {
  if (!closure || closure.kind !== "closure") opaque(`${role}: not a function literal`);
  const captures = new Map();
  const fp = fingerprintText(closure.node, closure.env, closure.mod, captures);
  const args = {};
  for (const [name, slot] of captures) {
    let v;
    for (let e = closure.env; e && e.vars; e = e.parent)
      if (e.vars.has(name)) {
        v = e.vars.get(name);
        break;
      }
    args[slot] = jsonConstant(v);
  }
  const named = FUNCTIONS[fp];
  if (!named) unported.set(fp, `${role}: ${closure.mod.source.slice(closure.node.start, closure.node.end).slice(0, 160)}`);
  return { fn: named ?? `unported:${fp}`, ...(captures.size && { args }) };
}

function jsonConstant(v) {
  if (v === UNDEF) return null;
  if (v === null || ["string", "number", "boolean"].includes(typeof v)) return v;
  if (Array.isArray(v)) return v.map(jsonConstant);
  if (v.kind === "set") return v.values.map(jsonConstant);
  if (v.kind) return { unsupported: v.kind };
  return Object.fromEntries(Object.entries(v).map(([k, x]) => [k, jsonConstant(x)]));
}

// ---- evaluator -----------------------------------------------------------
class Env {
  constructor(parent, mod) {
    this.parent = parent;
    this.mod = mod ?? parent?.mod;
    this.vars = new Map();
  }
  lookup(name) {
    for (let e = this; e; e = e.parent) if (e.vars.has(name)) return { env: e };
    return null;
  }
}

const stack = [];
function topLevel(mod, name) {
  if (mod.cache.has(name)) {
    const v = mod.cache.get(name);
    if (v === IN_PROGRESS) opaque(`cycle at ${name}`);
    return v;
  }
  if (mod.zod.has(name)) return { kind: "zodns" };
  if (mod.imports.has(name)) {
    const imp = mod.imports.get(name);
    const target = modules.get(imp.from);
    if (!target) return { kind: "external", name: `${imp.from}:${imp.name}` };
    return topLevel(target, target.exports.get(imp.name) ?? imp.name);
  }
  if (!mod.decls.has(name)) {
    if (name in globalBuiltins) return globalBuiltins[name];
    return { kind: "external", name };
  }
  mod.cache.set(name, IN_PROGRESS);
  const node = mod.decls.get(name);
  let value;
  try {
    if (!node) value = UNDEF;
    else if (node.type === "FunctionDeclaration") value = { kind: "closure", node, env: new Env(null, mod), mod, name };
    else if (node.type === "ClassDeclaration") value = { kind: "class", name };
    else value = evaluate(node, new Env(null, mod));
  } catch (e) {
    mod.cache.delete(name);
    throw e;
  }
  mod.cache.set(name, value);
  return value;
}
const IN_PROGRESS = Symbol("in progress");

const globalBuiltins = {
  Object: { kind: "global", name: "Object" },
  Array: { kind: "global", name: "Array" },
  Number: { kind: "global", name: "Number" },
  String: { kind: "global", name: "String" },
  Boolean: { kind: "builtin", name: "Boolean", call: (args) => truthy(args[0]) },
  Set: { kind: "global", name: "Set" },
  Map: { kind: "global", name: "Map" },
  RegExp: { kind: "global", name: "RegExp" },
  Math: { kind: "global", name: "Math" },
  undefined: UNDEF,
};

function truthy(v) {
  return !(v === UNDEF || v === null || v === false || v === 0 || v === "" || Number.isNaN(v));
}

function evaluate(n, env) {
  switch (n.type) {
    case "Literal":
      if (n.regex) return { kind: "regex", source: n.regex.pattern, flags: n.regex.flags };
      return n.value;
    case "TemplateLiteral": {
      let s = n.quasis[0].value.cooked;
      for (let i = 0; i < n.expressions.length; i++) {
        let part;
        try {
          part = evaluate(n.expressions[i], env);
        } catch {
          part = "${…}";
        }
        s += (typeof part === "object" ? "${…}" : String(part === UNDEF ? "undefined" : part)) + n.quasis[i + 1].value.cooked;
      }
      return s;
    }
    case "Identifier": {
      const found = env.lookup(n.name);
      if (found) return found.env.vars.get(n.name);
      return topLevel(env.mod, n.name);
    }
    case "ArrayExpression": {
      const out = [];
      for (const el of n.elements) {
        if (el.type === "SpreadElement") out.push(...iterate(evaluate(el.argument, env)));
        else out.push(evaluate(el, env));
      }
      return out;
    }
    case "ObjectExpression": {
      const out = {};
      for (const p of n.properties) {
        if (p.type === "SpreadElement") {
          const v = evaluate(p.argument, env);
          if (v === false || v === UNDEF || v === null) continue;
          if (typeof v !== "object" || v.kind) opaque("spread of non-object");
          Object.assign(out, v);
        } else {
          const key = p.computed ? evaluate(p.key, env) : p.key.type === "Identifier" ? p.key.name : p.key.value;
          out[key] = p.kind === "init" && !p.method ? evaluate(p.value, env) : { kind: "closure", node: p.value, env, mod: env.mod };
        }
      }
      return out;
    }
    case "ArrowFunctionExpression":
    case "FunctionExpression":
      return { kind: "closure", node: n, env, mod: env.mod };
    case "UnaryExpression": {
      if (n.operator === "void") return UNDEF;
      if (n.operator === "typeof") opaque("typeof");
      const v = evaluate(n.argument, env);
      if (n.operator === "!") return !truthy(v);
      if (n.operator === "-") return -v;
      opaque(`unary ${n.operator}`);
    }
    case "BinaryExpression": {
      const a = evaluate(n.left, env);
      const b = evaluate(n.right, env);
      switch (n.operator) {
        case "===":
          return a === b;
        case "!==":
          return a !== b;
        case "+":
          return a + b;
        case "-":
          return a - b;
        case "*":
          return a * b;
        case "/":
          return a / b;
        case "<":
          return a < b;
        case ">":
          return a > b;
        case "**":
          return a ** b;
      }
      opaque(`binary ${n.operator}`);
    }
    case "LogicalExpression": {
      const a = evaluate(n.left, env);
      if (n.operator === "&&") return truthy(a) ? evaluate(n.right, env) : a;
      if (n.operator === "||") return truthy(a) ? a : evaluate(n.right, env);
      if (n.operator === "??") return a === UNDEF || a === null ? evaluate(n.right, env) : a;
      opaque("logical");
    }
    case "ConditionalExpression":
      return truthy(evaluate(n.test, env)) ? evaluate(n.consequent, env) : evaluate(n.alternate, env);
    case "SequenceExpression": {
      let v;
      for (const e of n.expressions) v = evaluate(e, env);
      return v;
    }
    case "MemberExpression":
    case "ChainExpression": {
      const m = n.type === "ChainExpression" ? n.expression : n;
      if (m.type === "CallExpression") return evaluate(m, env);
      const obj = evaluate(m.object, env);
      if (m.optional && (obj === UNDEF || obj === null)) return UNDEF;
      const key = m.computed ? evaluate(m.property, env) : m.property.name;
      return member(obj, key);
    }
    case "CallExpression": {
      let callee, self;
      if (n.callee.type === "MemberExpression") {
        self = evaluate(n.callee.object, env);
        if (n.callee.optional && (self === UNDEF || self === null)) return UNDEF;
        const key = n.callee.computed ? evaluate(n.callee.property, env) : n.callee.property.name;
        callee = member(self, key);
      } else callee = evaluate(n.callee, env);
      if (n.optional && (callee === UNDEF || callee === null)) return UNDEF;
      const args = [];
      for (const a of n.arguments) {
        if (a.type === "SpreadElement") args.push(...iterate(evaluate(a.argument, env)));
        else args.push(evaluate(a, env));
      }
      return call(callee, args, self);
    }
    case "NewExpression": {
      const ctor = evaluate(n.callee, env);
      const args = n.arguments.map((a) => evaluate(a, env));
      if (ctor.kind === "global" && ctor.name === "Set") return { kind: "set", values: args[0] === undefined ? [] : [...iterate(args[0])] };
      if (ctor.kind === "global" && ctor.name === "RegExp") return { kind: "regex", source: args[0], flags: args[1] === undefined ? "" : args[1] };
      opaque(`new ${ctor.name ?? "?"}`);
    }
    case "ParenthesizedExpression":
      return evaluate(n.expression, env);
    case "AssignmentExpression": {
      const v = evaluate(n.right, env);
      if (n.left.type !== "Identifier") opaque("assignment target");
      const found = env.lookup(n.left.name);
      if (!found) opaque("assignment to a module variable");
      found.env.vars.set(n.left.name, n.operator === "=" ? v : opaque("compound assignment"));
      return v;
    }
  }
  opaque(`expression ${n.type}`);
}

function iterate(v) {
  if (Array.isArray(v)) return v;
  if (v && v.kind === "set") return v.values;
  if (typeof v === "string") return [...v];
  opaque("iterate");
}

function member(obj, key) {
  if (obj === UNDEF || obj === null) opaque(`member ${key} of undefined`);
  if (obj.kind === "zodns") return { kind: "zodfactory", name: key };
  if (obj.kind === "zodfactory" && obj.name === "coerce") return { kind: "zodfactory", name: `coerce.${key}` };
  if (isZod(obj)) return { kind: "zodmethod", name: key, schema: obj };
  if (obj.kind === "global") return { kind: "static", owner: obj.name, name: key };
  if (Array.isArray(obj)) {
    if (key === "length") return obj.length;
    if (typeof key === "number") return obj[key] ?? UNDEF;
    return { kind: "arraymethod", name: key, self: obj };
  }
  if (typeof obj === "string") {
    if (key === "length") return obj.length;
    return { kind: "stringmethod", name: key, self: obj };
  }
  if (obj.kind === "set") return { kind: "setmethod", name: key, self: obj };
  if (obj.kind === "closure" || obj.kind) opaque(`member ${key} of ${obj.kind}`);
  return Object.hasOwn(obj, key) ? obj[key] : UNDEF;
}

function callClosure(c, args) {
  const env = new Env(c.env, c.mod);
  c.node.params.forEach((p, i) => bind(p, args[i] === undefined ? UNDEF : args[i], env));
  if (c.node.body.type !== "BlockStatement") return evaluate(c.node.body, env);
  const r = run(c.node.body.body, env);
  return r && r.returned ? r.value : UNDEF;
}

function bind(pattern, value, env) {
  if (pattern.type === "Identifier") return env.vars.set(pattern.name, value);
  if (pattern.type === "AssignmentPattern") return bind(pattern.left, value === UNDEF ? evaluate(pattern.right, env) : value, env);
  if (pattern.type === "ObjectPattern") {
    for (const p of pattern.properties) {
      if (p.type === "RestElement") opaque("rest pattern");
      const key = p.key.type === "Identifier" ? p.key.name : p.key.value;
      bind(p.value, member(value, key), env);
    }
    return;
  }
  if (pattern.type === "ArrayPattern") {
    pattern.elements.forEach((el, i) => el && bind(el, value[i] ?? UNDEF, env));
    return;
  }
  opaque(`pattern ${pattern.type}`);
}

function run(statements, env) {
  for (const s of statements) {
    switch (s.type) {
      case "VariableDeclaration":
        for (const d of s.declarations) bind(d.id, d.init ? evaluate(d.init, env) : UNDEF, env);
        break;
      case "ExpressionStatement":
        evaluate(s.expression, env);
        break;
      case "ReturnStatement":
        return { returned: true, value: s.argument ? evaluate(s.argument, env) : UNDEF };
      case "IfStatement": {
        const branch = truthy(evaluate(s.test, env)) ? s.consequent : s.alternate;
        if (branch) {
          const r = run(branch.type === "BlockStatement" ? branch.body : [branch], new Env(env));
          if (r) return r;
        }
        break;
      }
      case "ForOfStatement": {
        for (const item of iterate(evaluate(s.right, env))) {
          const inner = new Env(env);
          bind(s.left.type === "VariableDeclaration" ? s.left.declarations[0].id : s.left, item, inner);
          const r = run(s.body.type === "BlockStatement" ? s.body.body : [s.body], inner);
          if (r) return r;
        }
        break;
      }
      case "BlockStatement": {
        const r = run(s.body, new Env(env));
        if (r) return r;
        break;
      }
      case "FunctionDeclaration":
        env.vars.set(s.id.name, { kind: "closure", node: s, env, mod: env.mod });
        break;
      default:
        opaque(`statement ${s.type}`);
    }
  }
  return null;
}

// Functions the bundle imports from its utility chunk, recognized by what
// their source does rather than by name.
function callExternal(c, args) {
  const src = c.mod.source.slice(c.node.start, c.node.end);
  if (/\.lazy\(/.test(src) && c.node.params.length === 1) return { kind: "lazy", fn: args[0], memo: undefined };
  return undefined;
}

function call(callee, args, self) {
  if (callee === UNDEF) opaque("call of undefined");
  switch (callee.kind) {
    case "closure": {
      const ext = callExternal(callee, args);
      if (ext) return ext;
      const src = callee.mod.source.slice(callee.node.start, callee.node.end);
      // The engine's deferredOptional(): an optional, lazily built schema.
      if (src.includes("deferredOptional()")) return Z({ t: "optional", inner: schemaOf(call(args[0], [])) });
      if (src.includes("Object.keys(s))je(c,u,r(s[u],u,s))")) return mapValues(args[0], args[1]);
      if (/^function \w+\(\w,\w\)\{return xe\(\w,\(\w,\w\)=>!\w\(\w,\w\)\)\}$/.test(src)) return omitBy(args[0], args[1]);
      return callClosure(callee, args);
    }
    case "lazy":
      if (callee.memo === undefined) {
        if (stack.includes(callee)) opaque("recursive lazy schema");
        stack.push(callee);
        try {
          callee.memo = call(callee.fn, []);
        } finally {
          stack.pop();
        }
      }
      return callee.memo;
    case "builtin":
      return callee.call(args, self);
    case "zodfactory":
      return zodFactory(callee.name, args);
    case "zodmethod":
      return zodMethod(callee.schema, callee.name, args);
    case "arraymethod":
      return arrayMethod(callee.self, callee.name, args);
    case "stringmethod":
      return stringMethod(callee.self, callee.name, args);
    case "setmethod":
      if (callee.name === "has") return callee.self.values.includes(args[0]);
      opaque(`Set.${callee.name}`);
    case "static":
      return staticCall(callee.owner, callee.name, args);
  }
  opaque(`call of ${callee.kind ?? typeof callee} ${callee.name ?? ""}`);
}

function mapValues(obj, fn) {
  const out = {};
  for (const [k, v] of Object.entries(obj)) out[k] = call(fn, [v, k, obj]);
  return out;
}
function omitBy(obj, fn) {
  const out = {};
  for (const [k, v] of Object.entries(obj)) if (!truthy(call(fn, [v, k]))) out[k] = v;
  return out;
}

function arrayMethod(self, name, args) {
  switch (name) {
    case "filter":
      return self.filter((v, i) => truthy(call(args[0], [v, i, self])));
    case "map":
      return self.map((v, i) => call(args[0], [v, i, self]));
    case "flatMap":
      return self.flatMap((v, i) => {
        const r = call(args[0], [v, i, self]);
        return Array.isArray(r) ? r : [r];
      });
    case "includes":
      return self.includes(args[0]);
    case "join":
      return self.join(args[0] === undefined ? "," : args[0]);
    case "slice":
      return self.slice(args[0], args[1]);
    case "concat":
      return self.concat(...args);
    case "some":
      return self.some((v, i) => truthy(call(args[0], [v, i, self])));
    case "every":
      return self.every((v, i) => truthy(call(args[0], [v, i, self])));
    case "at":
      return self.at(args[0]) ?? UNDEF;
    case "push":
      self.push(...args);
      return self.length;
    case "find":
      return self.find((v, i) => truthy(call(args[0], [v, i, self]))) ?? UNDEF;
  }
  opaque(`Array.${name}`);
}
function stringMethod(self, name, args) {
  if (["toLowerCase", "toUpperCase", "trim", "slice", "replace", "replaceAll", "split", "startsWith", "endsWith", "includes"].includes(name))
    return self[name](...args.map((a) => (a && a.kind === "regex" ? new RegExp(a.source, a.flags) : a)));
  opaque(`String.${name}`);
}
function staticCall(owner, name, args) {
  if (owner === "Object" && name === "fromEntries") return Object.fromEntries(args[0]);
  if (owner === "Object" && name === "entries") return Object.entries(args[0]);
  if (owner === "Object" && name === "keys") return Object.keys(args[0]);
  if (owner === "Object" && name === "values") return Object.values(args[0]);
  if (owner === "Object" && name === "freeze") return args[0];
  if (owner === "Array" && name === "isArray") return Array.isArray(args[0]);
  opaque(`${owner}.${name}`);
}

// ---- zod -----------------------------------------------------------------
function schemaOf(v) {
  if (isZod(v)) return v.node;
  opaque(`not a schema: ${v && (v.kind ?? typeof v)}`);
}
function shapeOf(obj) {
  const shape = {};
  for (const [k, v] of Object.entries(obj)) shape[k] = schemaOf(v);
  return shape;
}
function message(arg) {
  if (typeof arg === "string") return arg;
  if (arg && typeof arg === "object" && !arg.kind && typeof arg.message === "string") return arg.message;
  return undefined;
}
function regexOf(v) {
  if (!v || v.kind !== "regex") opaque("regex");
  return { source: v.source, flags: v.flags };
}

function zodFactory(name, args) {
  switch (name) {
    case "string":
    case "number":
    case "boolean":
    case "null":
    case "undefined":
    case "unknown":
    case "any":
    case "never":
      return Z({ t: name });
    case "int":
      return Z({ t: "number", checks: [["int"]] });
    case "coerce.string":
      return Z({ t: "string", coerce: true });
    case "literal":
      return Z({ t: "literal", values: Array.isArray(args[0]) ? args[0] : [args[0] === UNDEF ? null : args[0]] });
    case "enum":
      return Z({ t: "enum", values: Array.isArray(args[0]) ? args[0] : Object.values(args[0]) });
    case "array":
      return Z({ t: "array", items: schemaOf(args[0]) });
    case "object":
      return Z({ t: "object", shape: shapeOf(args[0] ?? {}), mode: "strip" });
    case "looseObject":
      return Z({ t: "object", shape: shapeOf(args[0] ?? {}), mode: "passthrough" });
    case "strictObject":
      return Z({ t: "object", shape: shapeOf(args[0] ?? {}), mode: "strict" });
    case "record":
      return Z({ t: "record", key: schemaOf(args[0]), value: schemaOf(args[1]) });
    case "partialRecord":
      return Z({ t: "record", key: schemaOf(args[0]), value: schemaOf(args[1]), partial: true });
    case "union":
      return Z({ t: "union", options: args[0].map(schemaOf) });
    case "discriminatedUnion":
      return Z({ t: "union", options: args[1].map(schemaOf) });
    case "intersection":
      return Z({ t: "intersection", left: schemaOf(args[0]), right: schemaOf(args[1]) });
    case "preprocess":
      return Z({ t: "pipe", in: { t: "transform", ...fnRef(args[0], "preprocess") }, out: schemaOf(args[1]) });
    case "lazy":
      return Z(schemaOf(call(args[0], [])));
    case "custom":
      return Z({ t: "check", inner: { t: "any" }, ...(args[0] ? fnRef(args[0], "custom") : { fn: "always" }) });
  }
  opaque(`z.${name}`);
}

function addCheck(s, check) {
  return Z({ ...s.node, checks: [...(s.node.checks ?? []), check] });
}

function zodMethod(s, name, args) {
  const node = s.node;
  switch (name) {
    case "optional":
      return Z({ t: "optional", inner: node });
    case "nullable":
      return Z({ t: "nullable", inner: node });
    case "nullish":
      return Z({ t: "optional", inner: { t: "nullable", inner: node } });
    case "catch":
      if (args[0] && args[0].kind === "closure") return Z({ t: "catch", inner: node, ...fnRef(args[0], "catch") });
      if (args[0] === UNDEF) return Z({ t: "catch", inner: node });
      // An object handed to catch is a sentinel a later transform filters out by identity.
      return Z({ t: "catch", inner: node, value: jsonConstant(args[0]), ...(args[0] && typeof args[0] === "object" && !Array.isArray(args[0]) && { sentinel: true }) });
    case "default":
    case "prefault":
      return Z({ t: "default", inner: node, value: args[0] });
    case "transform":
      return Z({ t: "pipe", in: node, out: { t: "transform", ...fnRef(args[0], "transform") } });
    case "pipe":
      return Z({ t: "pipe", in: node, out: schemaOf(args[0]) });
    case "or":
      return Z({ t: "union", options: [node, schemaOf(args[0])] });
    case "and":
      return Z({ t: "intersection", left: node, right: schemaOf(args[0]) });
    case "refine":
    case "superRefine":
    case "check":
      if (args[0] && args[0].kind !== "closure") opaque(`${name} with a non-function`);
      return Z({ t: "check", inner: node, ...fnRef(args[0], name), ...(message(args[1]) && { message: message(args[1]) }) });
    case "describe":
    case "meta":
    case "readonly":
    case "brand":
      return s;
    case "passthrough":
      return Z({ ...node, mode: "passthrough" });
    case "strict":
      return Z({ ...node, mode: "strict" });
    case "strip":
      return Z({ ...node, mode: "strip" });
    case "catchall":
      return Z({ ...node, catchall: schemaOf(args[0]) });
    case "extend":
    case "safeExtend":
      if (node.t !== "object") opaque(`${name} of ${node.t}`);
      return Z({ ...node, shape: { ...node.shape, ...shapeOf(args[0]) } });
    case "omit": {
      const shape = { ...node.shape };
      for (const k of Object.keys(args[0])) delete shape[k];
      return Z({ ...node, shape });
    }
    case "pick": {
      const shape = {};
      for (const k of Object.keys(args[0])) shape[k] = node.shape[k];
      return Z({ ...node, shape });
    }
    case "unwrap":
      if (node.inner) return Z(node.inner);
      if (node.items) return Z(node.items);
      opaque("unwrap");
    case "int":
      return addCheck(s, ["int"]);
    case "positive":
      return addCheck(s, ["gt", 0]);
    case "nonnegative":
      return addCheck(s, ["gte", 0]);
    case "gt":
    case "gte":
    case "lt":
    case "lte":
      return addCheck(s, [name, args[0]]);
    case "min":
      return addCheck(s, [node.t === "number" ? "gte" : "min", args[0]]);
    case "max":
      return addCheck(s, [node.t === "number" ? "lte" : "max", args[0]]);
    case "length":
      return addCheck(s, ["length", args[0]]);
    case "nonempty":
      return addCheck(s, ["min", 1]);
    case "regex":
      return addCheck(s, ["regex", regexOf(args[0])]);
    case "startsWith":
    case "endsWith":
    case "includes":
      return addCheck(s, [name, args[0]]);
    case "url":
      return addCheck(s, ["url"]);
    case "trim":
    case "toLowerCase":
    case "toUpperCase":
      return addCheck(s, [name]);
    case "shape":
      return node.shape;
  }
  opaque(`.${name}()`);
}

// ---- main ----------------------------------------------------------------
let builder;
for (const mod of modules.values()) {
  for (const [name, node] of mod.decls) {
    if (node?.type !== "FunctionDeclaration") continue;
    const src = mod.source.slice(node.start, node.end);
    if (src.includes("apiKeyHelper:") && src.includes("permissions:") && src.includes("strictPolicyHelperKeys"))
      builder = { mod, name };
  }
}
if (!builder) {
  console.error("settings schema builder not found");
  process.exit(1);
}
// `settingsSchema` builds with the feature list the build enables (the call
// it makes when it builds the document schema).
const doc = builder.mod.source.match(/new \w+\((\w+)\((\w+)\(\)\),\s*\w+\)\)/);
if (!doc || doc[1] !== builder.name) {
  console.error("document schema call not found");
  process.exit(1);
}
const features = call(topLevel(builder.mod, doc[2]), []);
const fields = call(topLevel(builder.mod, builder.name), [features]);
const shape = {};
const failed = {};
for (const [key, thunk] of Object.entries(fields)) {
  if (thunk === false || thunk === UNDEF) continue;
  try {
    shape[key] = schemaOf(call(thunk, []));
  } catch (e) {
    if (!(e instanceof Opaque)) throw e;
    failed[key] = e.message;
    shape[key] = { t: "unported", why: e.message };
  }
}
// The restrictive-key table (the engine's list of { path, restrictive }
// rows): the parser drops a null value of each top-level restrictive key.
let restrictive;
for (const mod of modules.values())
  for (const [name, node] of mod.decls)
    if (node && mod.source.slice(node.start, node.end).includes('{path:["allowManagedPermissionRulesOnly"],restrictive:'))
      restrictive = call(topLevel(mod, name), []).map(({ path, restrictive: value }) => ({ path, restrictive: jsonConstant(value) }));
if (!restrictive) {
  console.error("restrictive-key table not found");
  process.exit(1);
}
const out = { generatedFrom: "@anthropic-ai/claude-agent-sdk " + JSON.parse(readFileSync(join(dir, "package.json"))).version, restrictive, shape };
process.stdout.write(JSON.stringify(out, null, 1) + "\n");
for (const [k, why] of Object.entries(failed)) console.error(`field ${k}: not extracted (${why})`);
for (const [fp, what] of unported) console.error(`function ${fp}: ${what}`);
if (Object.keys(failed).length || unported.size) process.exit(2);
