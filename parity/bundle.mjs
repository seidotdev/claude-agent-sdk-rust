// Shared by extract_settings_schema.mjs and check_ported_sources.mjs: parse
// the bundle's `sdk.mjs` and `core*.mjs` chunks with acorn (never run them)
// and fingerprint a piece of their syntax.
import { readFileSync, readdirSync } from "node:fs";
import { createHash } from "node:crypto";
import { join } from "node:path";

const acorn = await import(process.env.ACORN ?? "acorn");

// file -> { file, source, decls, imports, exports, zod }. `decls` maps each
// top-level name to its FunctionDeclaration, ClassDeclaration or variable
// initializer; `zod` holds the local names of `zod/v4` namespace imports.
export function loadModules(dir, { lazyInits = false } = {}) {
  const modules = new Map();
  // `sdk.mjs` (the session functions) first, so a core chunk still wins
  // where the schema extractor keeps the last declaration it finds.
  const files = readdirSync(dir).filter((f) => /^core.*\.mjs$/.test(f));
  for (const file of ["sdk.mjs", ...files]) {
    const source = readFileSync(join(dir, file), "utf8");
    const ast = acorn.parse(source, { ecmaVersion: "latest", sourceType: "module" });
    const mod = { file, source, decls: new Map(), imports: new Map(), exports: new Map(), zod: new Set() };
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
    // esbuild's lazy module init, `var a; var init = k(() => { a = <value>, ... })`:
    // with `lazyInits`, the assignment is the declaration of a name declared
    // without a value, so a closure keeps the constants such a block sets.
    for (const node of lazyInits ? ast.body : []) {
      if (node.type !== "VariableDeclaration") continue;
      for (const d of node.declarations) {
        const fn = d.init?.type === "CallExpression" && d.init.arguments.length === 1 && d.init.arguments[0];
        if (!fn || fn.type !== "ArrowFunctionExpression" || fn.body.type !== "BlockStatement") continue;
        for (const st of fn.body.body) {
          if (st.type !== "ExpressionStatement") continue;
          const exprs = st.expression.type === "SequenceExpression" ? st.expression.expressions : [st.expression];
          for (const e of exprs)
            if (e.type === "AssignmentExpression" && e.operator === "=" && e.left.type === "Identifier" && mod.decls.get(e.left.name) === null)
              mod.decls.set(e.left.name, e.right);
        }
      }
    }
    modules.set(file, mod);
  }
  return modules;
}

// The names a function (or any node) binds: parameters, variables, function
// names, catch parameters.
export function bindings(node, out = new Set()) {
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

// Fingerprint of a node's syntax: node types, operators, literals and
// property names as written; every other identifier as `ident(name)`
// returns it (the caller renames names in order of appearance).
export function fingerprint(node, ident) {
  let text = "";
  const walk = (n, parent, key) => {
    if (!n || typeof n !== "object") return;
    if (Array.isArray(n)) return n.forEach((c) => walk(c, parent, key));
    if (n.type === "Identifier") {
      const isProperty =
        (parent?.type === "MemberExpression" && key === "property" && !parent.computed) ||
        (parent?.type === "Property" && key === "key" && !parent.computed);
      text += (isProperty ? `.${n.name}` : ident(n.name)) + " ";
      return;
    }
    text += n.type + (n.operator ?? "") + (n.type === "Literal" ? (n.bigint ? `${n.bigint}n` : JSON.stringify(n.regex ?? n.value)) : "") + (n.computed ? "[]" : "") + " ";
    if (n.type === "TemplateElement") text += JSON.stringify(n.value.cooked) + " ";
    for (const k of Object.keys(n)) {
      if (["type", "start", "end", "raw", "operator", "regex", "value", "computed"].includes(k)) continue;
      walk(n[k], n, k);
    }
  };
  walk(node, null, null);
  return createHash("sha256").update(text).digest("hex").slice(0, 16);
}
