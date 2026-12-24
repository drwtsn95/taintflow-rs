"use strict";
const test = require("node:test");
const assert = require("node:assert");
const {refTransform, refTaintOnly} = require("./babel-ref.js");

test("refTransform has the expected output shape", () => {
    const {code, map} = refTransform("a.b(c)", {sourceType: "script", filename: "u.js"});
    assert.ok(code.startsWith("/* taintflow:transformed */"));
    assert.ok(code.includes('taintflow.intercept({type:"CallExpression",callee:()=>taintflow.intercept({type:"MemberExpression"'));
    assert.equal(map.sources[0], "u.js");
});
test("refTaintOnly does not lower", () => {
    assert.ok(refTaintOnly("var f=function(){}", {sourceType: "script"}).code.includes("function"));
});
test("refTransform lowers to ES5", () => {
    const {code} = refTransform("let f=()=>1", {sourceType: "script", filename: "u.js"});
    assert.ok(!code.includes("=>1") && !code.includes("let "));
});
test("refTransform throws on syntax error", () => {
    assert.throws(() => refTransform("a b c", {sourceType: "script", filename: "u.js"}));
});

// ---- options ----
const {referenceOptions} = require("./options.js");
const S = {sourceType: "script"};

test("runtimeName: the vector of the option", () => {
    assert.equal(refTaintOnly("a.b(c); taintflow.x;", {...S, options: {runtimeName: "__rt"}}).code,
        '/* taintflow:transformed */__rt.intercept({type:"CallExpression",callee:()=>__rt.intercept({type:"MemberExpression",object:()=>new __rt.Identifier(()=>a),property:()=>new __rt.RValue("b")}),arguments:()=>[new __rt.Identifier(()=>c)]}).value;__rt.intercept({type:"MemberExpression",object:()=>new __rt.Identifier(()=>taintflow),property:()=>new __rt.RValue("x")}).value;');
});
test("runtimeName: absent or null is the plugin as it is", () => {
    const src = "a.b(c); taintflow.x(y); if (z) {}";
    const plain = refTaintOnly(src, S).code;
    assert.ok(plain.includes("new taintflow.Identifier(()=>taintflow)"));
    assert.equal(refTaintOnly(src, {...S, options: {runtimeName: null}}).code, plain);
    // The renamed copy does not leak into the plain plugin.
    refTaintOnly(src, {...S, options: {runtimeName: "__rt"}});
    assert.equal(refTaintOnly(src, S).code, plain);
});
test("runtimeName: every runtime reference renamed, also in helpers; upper-case names", () => {
    const {code} = refTransform("class A extends B { m() { return [...this.x] } } for (const v of w) if (v) f(v);",
        {sourceType: "script", filename: "u.js", options: {runtimeName: "RT"}});
    const plain = refTransform("class A extends B { m() { return [...this.x] } } for (const v of w) if (v) f(v);",
        {sourceType: "script", filename: "u.js"}).code;
    assert.ok(!code.slice(27).includes("taintflow"), code);
    assert.equal(code.replace(/\bRT\./g, "taintflow."), plain);
});
test("runtimeName: members of the runtime object are not intercepted", () => {
    const o = {...S, options: {runtimeName: "__rt"}};
    assert.equal(refTaintOnly("__rt.x; __rt[k]; __rt.f(a); new __rt.C(b); __rt.x = 1;", o).code,
        "/* taintflow:transformed */__rt.x;__rt[k];__rt.f(a);new __rt.C(b);__rt.x=1;");
    // Matched by name, also where a binding of that name is in scope.
    assert.equal(refTaintOnly("function f(__rt) { return __rt.x }", o).code, "/* taintflow:transformed */function f(__rt){return __rt.x}");
});
test("runtimeName: invalid names throw", () => {
    for (const n of ["1x", "a-b", "class", "let", "await", "", 1, "arguments", "eval", "undefined", "NaN", "Infinity", "globalThis"]) {
        assert.throws(() => refTaintOnly("a", {...S, options: {runtimeName: n}}), /invalid runtimeName/);
    }
});
const SD = {runtimeName: "__rt", strictDescriptions: true};
const member = (o, p, strict) => `{type:"MemberExpression",object:()=>new __rt.Identifier(()=>${o}),property:()=>new __rt.RValue("${p}")${strict ? ",strict:true" : ""}}`;

test("strictDescriptions: the vectors of the option", () => {
    assert.equal(refTaintOnly("'use strict'; a.b = 1; delete a.c;", {...S, options: SD}).code,
        '/* taintflow:transformed */"use strict";__rt.intercept({type:"MemberExpression",object:()=>new __rt.Identifier(()=>a),property:()=>new __rt.RValue("b"),strict:true}).value=1;__rt.intercept({type:"UnaryExpression",operator:"delete",argument:()=>__rt.intercept({type:"MemberExpression",object:()=>new __rt.Identifier(()=>a),property:()=>new __rt.RValue("c"),strict:true}),strict:true}).value;');
    assert.equal(refTaintOnly("a.b = 1;", {sourceType: "module", options: SD}).code,
        '/* taintflow:transformed */__rt.intercept({type:"MemberExpression",object:()=>new __rt.Identifier(()=>a),property:()=>new __rt.RValue("b"),strict:true}).value=1;');
    assert.equal(refTaintOnly("function f() { 'use strict'; return a.b } g.h;", {...S, options: SD}).code,
        '/* taintflow:transformed */function f(){"use strict";return __rt.intercept({type:"MemberExpression",object:()=>new __rt.Identifier(()=>a),property:()=>new __rt.RValue("b"),strict:true}).value}__rt.intercept({type:"MemberExpression",object:()=>new __rt.Identifier(()=>g),property:()=>new __rt.RValue("h")}).value;');
});
test("strictDescriptions: absent, false or null is the plugin as it is", () => {
    const src = "'use strict'; a.b = 1; delete a.c;";
    const plain = refTaintOnly(src, {...S, options: {runtimeName: "__rt"}}).code;
    assert.ok(!plain.includes("strict:true"));
    for (const v of [false, null]) assert.equal(refTaintOnly(src, {...S, options: {runtimeName: "__rt", strictDescriptions: v}}).code, plain);
    assert.equal(refTaintOnly(src, {...S, options: SD}).code.replace(/,strict:true\}/g, "}"), plain);
    assert.throws(() => refTaintOnly(src, {...S, options: {strictDescriptions: 1}}), /invalid strictDescriptions/);
});
test("strictDescriptions: directives, nesting, object members", () => {
    const n = (src) => refTaintOnly(src, {...S, options: SD}).code.split(",strict:true}").length - 1;
    assert.equal(n("'a'; 'use strict'; x.y"), 1);
    assert.equal(n("x.y; 'use strict'; z.w"), 0);
    assert.equal(n("('use strict'); x.y"), 0);
    assert.equal(n("'use\\x20strict'; x.y"), 0);
    assert.equal(n("function f() { a.b; function g() { 'use strict'; c.d; var h = function () { e.f }; var i = () => g.h } }"), 3);
    assert.equal(n("var f = () => { 'use strict'; a.b }; c.d"), 1);
    assert.equal(n("var o = { [a.b]() { 'use strict'; c.d }, get [e.f]() { 'use strict'; return g.h }, set x(v) { 'use strict'; i.j = v } }"), 3);
    assert.equal(n("'use strict'; f.g(a.b); typeof c.d; void e.f; delete g[h]; i.j = 1;"), 7);
});
test("strictDescriptions: a member of a strict function or class literal is not strict", () => {
    const full = (src) => refTransform(src, {sourceType: "script", filename: "u.js", options: SD}).code;
    for (const src of ["0, function () { 'use strict' }.name = 1;", "0, function () { 'use strict' }['name'] = 1;",
        "0, class {}.prototype = 1;", "var x = class { static s = 1 }.s;"]) {
        assert.ok(!full(src).includes("strict:true"), src);
    }
    const code = full("!function () { 'use strict'; a.b }.call(this);");
    assert.ok(code.includes(member("a", "b", true)), code);
    assert.ok(code.includes('property:()=>new __rt.RValue("call")}'), code);
});
// The class parts that lowering moves out of the strict wrapper function are strict code
// in the original; strictness read off the lowered program alone would miss them.
test("strictDescriptions: lowered class in a sloppy script (ECMAScript)", () => {
    const {code} = refTransform("class C extends a.b { m() { a.c = 1 } static x = a.d; [a.e]() {} static { a.f = 1 } } g.h",
        {sourceType: "script", filename: "u.js", options: SD});
    for (const p of ["b", "c", "d", "e", "f"]) assert.ok(code.includes(member("a", p, true)), `a.${p}: ${code}`);
    assert.ok(code.includes(member("g", "h", false)), code);
    // Helpers are program-level code: sloppy here.
    const plain = refTransform("class C { m() { a.c = 1 } }", {sourceType: "script", filename: "u.js", options: SD}).code;
    const helpers = plain.slice(0, plain.indexOf("var C="));
    assert.ok(helpers.includes("function _classCallCheck(") && !helpers.includes("strict:true"), plain);
});
test("strictDescriptions: generator body with a directive", () => {
    const {code} = refTransform("function* g() { 'use strict'; yield a.b } c.d", {sourceType: "script", filename: "u.js", options: SD});
    assert.ok(code.includes(member("a", "b", true)) && code.includes(member("c", "d", false)), code);
});

test("options the reference does not implement throw; Rust-only keys are dropped", () => {
    assert.throws(() => referenceOptions({someOption: true}), /not implemented/);
    assert.deepEqual(referenceOptions({sourceMap: false, _lowering: "none", wrapTryCatch: true, runtimeName: null}), {});
    assert.deepEqual(referenceOptions({runtimeName: "__rt"}), {runtimeName: "__rt"});
});
