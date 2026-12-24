"use strict";
// Module API of a program: import/export specifier names and source strings.
// Lowering may rename locals, but never these.

const name = (n) => (n.type === "Literal" ? `"${n.value}"` : n.name);

/**
 * → sorted list of strings:
 *   import <source> <imported>|default|*        (one per specifier; side-effect import: "import <source>")
 *   export <exported> [from <source> <local>]   (named, re-exports, `export *`, declarations, default)
 */
function moduleApi(ast) {
    const out = [];
    for (const n of ast.body) {
        switch (n.type) {
            case "ImportDeclaration":
                if (n.specifiers.length === 0) out.push(`import ${n.source.value}`);
                for (const s of n.specifiers) {
                    out.push(`import ${n.source.value} ${s.type === "ImportDefaultSpecifier" ? "default"
                        : s.type === "ImportNamespaceSpecifier" ? "*" : name(s.imported)}`);
                }
                break;
            case "ExportNamedDeclaration":
                if (n.declaration) {
                    const d = n.declaration;
                    const ids = d.type === "VariableDeclaration" ? d.declarations.flatMap((x) => patternNames(x.id)) : [d.id.name];
                    for (const id of ids) out.push(`export ${id}`);
                }
                for (const s of n.specifiers) {
                    out.push(n.source ? `export ${name(s.exported)} from ${n.source.value} ${name(s.local)}` : `export ${name(s.exported)}`);
                }
                break;
            case "ExportAllDeclaration":
                out.push(`export ${n.exported ? name(n.exported) : "*"} from ${n.source.value} *`);
                break;
            case "ExportDefaultDeclaration":
                out.push("export default");
                break;
        }
    }
    return out.sort();
}

function patternNames(p) {
    switch (p.type) {
        case "Identifier": return [p.name];
        case "ObjectPattern": return p.properties.flatMap((x) => patternNames(x.type === "RestElement" ? x.argument : x.value));
        case "ArrayPattern": return p.elements.filter(Boolean).flatMap(patternNames);
        case "AssignmentPattern": return patternNames(p.left);
        case "RestElement": return patternNames(p.argument);
        default: return [];
    }
}

/**
 * `export * as ns from "m"` is lowered (export-namespace-from) to
 * `import * as _ns from "m"; export {_ns as ns}`: map it to that form.
 */
function lowerNamespaceExports(api) {
    return api.flatMap((s) => {
        const m = /^export (.+) from (.+) \*$/.exec(s);
        return m && m[1] !== "*" ? [`import ${m[2]} *`, `export ${m[1]}`] : [s];
    }).sort();
}

module.exports = {moduleApi, lowerNamespaceExports};
