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
test("options the reference does not implement throw; Rust-only keys are dropped", () => {
    assert.throws(() => referenceOptions({someOption: true}), /not implemented/);
    assert.deepEqual(referenceOptions({sourceMap: false, _lowering: "none", wrapTryCatch: true, runtimeName: null}), {});
    assert.deepEqual(referenceOptions({runtimeName: "__rt"}), {runtimeName: "__rt"});
});
