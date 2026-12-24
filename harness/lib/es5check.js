"use strict";
// Robustness run: what may remain in the output after the ES5 lowering.

const {visit, RUNTIME} = require("./normalize.js");

// Name of the runtime global of the output being checked (option `runtimeName`).
let runtime = RUNTIME;
// `let`/`const` are kept (option `lowering.exclude` with `block-scoping`).
let lexical = false;

const isRuntimeMember = (n) => n.type === "MemberExpression" && n.object.type === "Identifier" && n.object.name === runtime;

/** Arrow made by interception: `() => new RT.X(…)`, `() => RT.intercept(…)`, `() => [ … ]`. */
function isInterceptArrow(n) {
    if (n.params.length !== 0 || n.body.type === "BlockStatement" || n.async || n.generator) return false;
    const b = n.body;
    if (b.type === "ArrayExpression") return true;
    if (b.type === "NewExpression" && isRuntimeMember(b.callee)) return true;
    return b.type === "CallExpression" && isRuntimeMember(b.callee) &&
        b.callee.property.type === "Identifier" && b.callee.property.name === "intercept";
}

/** `() => x` quoted by `new RT.Identifier(() => x)`. */
function isIdentifierQuote(n, parent) {
    return n.params.length === 0 && n.body.type === "Identifier" && !n.async &&
        parent && parent.type === "NewExpression" && isRuntimeMember(parent.callee) &&
        parent.callee.property.name === "Identifier" && parent.arguments.length === 1 && parent.arguments[0] === n;
}

/** `RT.forInObject(<identifier>)` */
const isForInObject = (n) => n && n.type === "CallExpression" && isRuntimeMember(n.callee) &&
    n.callee.property.type === "Identifier" && n.callee.property.name === "forInObject" &&
    n.arguments.length === 1 && n.arguments[0].type === "Identifier";

const constOf = (n) => n && n.type === "VariableDeclaration" && n.kind === "const" && n.declarations.length === 1 &&
    n.declarations[0].id.type === "Identifier" ? n.declarations[0].id.name : null;

/**
 * The block-scoped `const` temporaries of the `forIn` option, which stay in ES5 output:
 * `{ const $o = RIGHT; LABELS for (const $k in RT.forInObject($o)) … }`.
 */
function forInTemporaries(ast) {
    const out = new Set();
    visit(ast, (n) => {
        if (n.type !== "BlockStatement" || n.body.length < 2) return;
        const obj = constOf(n.body.at(-2));
        let loop = n.body.at(-1);
        while (loop.type === "LabeledStatement") loop = loop.body;
        if (obj === null || loop.type !== "ForInStatement" || !isForInObject(loop.right) ||
            loop.right.arguments[0].name !== obj || constOf(loop.left) === null || loop.left.declarations[0].init) return;
        out.add(n.body.at(-2));
        out.add(loop.left);
    });
    return out;
}

/** Forbidden nodes, as `kind` strings, with a sample position. */
function forbidden(n, parent) {
    switch (n.type) {
        case "ClassDeclaration": case "ClassExpression": case "TemplateLiteral": case "SpreadElement":
        case "RestElement": case "ObjectPattern": case "ArrayPattern": case "ForOfStatement": case "ChainExpression":
            return n.type;
        case "VariableDeclaration":
            if (lexical && (n.kind === "let" || n.kind === "const")) return null;
            return n.kind !== "var" ? `VariableDeclaration(${n.kind})` : null;
        case "FunctionDeclaration": case "FunctionExpression": case "ArrowFunctionExpression":
            if (n.async) return `async ${n.type}`;
            if (n.generator) return `generator ${n.type}`;
            if (n.type === "ArrowFunctionExpression" && !isInterceptArrow(n) && !isIdentifierQuote(n, parent)) return "ArrowFunctionExpression(user)";
            return null;
        case "BinaryExpression": case "AssignmentExpression":
            return n.operator === "**" || n.operator === "**=" ? `operator ${n.operator}` : null;
        default:
            return null;
    }
}

/** Other post-ES5 syntax: reported for information, not a failure. */
function informational(n, parent, key) {
    switch (n.type) {
        case "MetaProperty": return `${n.meta.name}.${n.property.name}`;
        case "VariableDeclaration": return lexical && n.kind !== "var" ? `VariableDeclaration(${n.kind})` : null;
        case "ImportExpression": return "import()";
        case "Super": case "YieldExpression": case "AwaitExpression": case "TaggedTemplateExpression":
        case "AssignmentPattern": case "ImportDeclaration": case "ExportNamedDeclaration":
        case "ExportDefaultDeclaration": case "ExportAllDeclaration": case "PropertyDefinition": case "StaticBlock":
            return n.type;
        case "Property":
            if (n.computed) return "computed key";
            if (n.shorthand) return "shorthand property";
            if (n.method) return "method";
            return null;
        case "Literal":
            if (n.bigint !== undefined) return "BigInt";
            if (n.regex && /[uysvd]/.test(n.regex.flags)) return `regex /${n.regex.flags}`;
            return null;
        case "ForInStatement": case "ForStatement": case "WhileStatement": case "DoWhileStatement":
            return null;
        default:
            return null;
    }
}

/** What the options keep of post-ES5 syntax: `{lexical}` (`let`/`const`). */
function allowedBy(options) {
    const exclude = options?.lowering?.exclude;
    return {lexical: Array.isArray(exclude) && exclude.includes("block-scoping")};
}

/**
 * → {forbidden: {kind: count}, samples: [{kind, start}], info: {kind: count}}.
 * `allow` (`allowedBy`): kept syntax that is information, not a failure.
 */
function es5Check(ast, runtimeName = RUNTIME, allow = {}) {
    runtime = runtimeName;
    lexical = !!allow.lexical;
    const out = {forbidden: {}, samples: [], info: {}};
    const temporaries = forInTemporaries(ast);
    visit(ast, (n, parent, key) => {
        if (temporaries.has(n)) {
            out.info["for-in const"] = (out.info["for-in const"] || 0) + 1;
            return;
        }
        const f = forbidden(n, parent);
        if (f) {
            out.forbidden[f] = (out.forbidden[f] || 0) + 1;
            if (out.samples.length < 5) out.samples.push({kind: f, start: n.start});
        }
        const i = informational(n, parent, key);
        if (i) out.info[i] = (out.info[i] || 0) + 1;
    });
    return out;
}

module.exports = {es5Check, allowedBy};
