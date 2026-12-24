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

// ---- sourceMarkers ----
const {markersOf, expectedMarkers, sourceMarkersPlugin} = require("./source-markers.js");
const M = {...S, filename: "u.js", options: {sourceMarkers: {scriptId: "ID"}, runtimeName: "__rt"}};
const ranges = (code) => markersOf(code).map((m) => [m.start, m.end]).sort((a, b) => a[0] - b[0] || a[1] - b[1]);

test("sourceMarkers: the vectors of the option", () => {
    const src = "function f(a) { return a }\nvar g = (x) => x * 2;\nclass C { m() {} }\nclass D extends C { constructor() { super() } }\nvar o = { get p() { return 1 } };";
    assert.deepEqual(ranges(refTransform(src, M).code), [[0, 26], [35, 47], [49, 67], [59, 65], [68, 115], [126, 146]]);
    assert.deepEqual(ranges(refTransform("function e() {}\nclass K {}\nvar h = () => {};", M).code), [[0, 15], [16, 26], [35, 43]]);
    assert.equal(refTransform("let b = () => a", M).code, "/* taintflow:transformed */var b=function b(){return/*tf:ID:8:15*/a};");
});
test("sourceMarkers: default constructors, static methods, UTF-16 offsets", () => {
    const {code} = require("@babel/core").transformSync("class K {} class E extends K {}", {plugins: [sourceMarkersPlugin("ID")],
        compact: true, babelrc: false, configFile: false});
    assert.equal(code, "class K{constructor(){/*tf:ID:0:10*/void 0;}}class E extends K{constructor(...args){/*tf:ID:11:31*/super(...args);}}");
    const src = "class A { static /*c*/ m(){} }";
    assert.deepEqual(ranges(refTaintOnly(src, M).code), [[0, 30], [23, 28]]);
    assert.deepEqual(ranges(refTaintOnly("var s='😀'; function f(){}", M).code), [[12, 26]]);
});
test("sourceMarkers: nothing for a transformed program; expectedMarkers agrees", () => {
    const t = "/* taintflow:transformed */var f=function(){/*tf:ID:8:32*/return 1}";
    assert.deepEqual(ranges(refTaintOnly(t, M).code), [[8, 32]]);
    const src = "function f(a = () => 1) {} class K { constructor() {} static s() {} } var o = { get p() {}, m: async () => 0 };";
    assert.deepEqual(expectedMarkers(src, {sourceType: "script", scriptId: "ID"}),
        ranges(refTaintOnly(src, M).code).map((r) => r.join(":")).sort());
    assert.throws(() => refTaintOnly("a", {...S, options: {sourceMarkers: {scriptId: "a:b"}}}), /invalid sourceMarkers.scriptId/);
});

// ---- coercionMethods ----
const C = {...S, filename: "u.js", options: {runtimeName: "__rt", coercionMethods: true}};
const count = (code) => code.split("coercionResult(").length - 1;
const anonymous = (code) => code.replace(/function (toString|valueOf|toJSON|value)\(/g, "function(");

test("coercionMethods: the vectors of the option", () => {
    const mv = '__rt.intercept({type:"MemberExpression",object:()=>new __rt.RValue(this),property:()=>new __rt.RValue("v")}).value';
    assert.equal(anonymous(refTransform("var o = { toString() { return this.v }, valueOf: function () { return 1 }, toJSON: () => x }; o.toString = function () { return 'a' };", C).code),
        `/* taintflow:transformed */var o={toString:function(){return __rt.coercionResult(${mv});},valueOf:function(){return __rt.coercionResult(1);},toJSON:function(){return __rt.coercionResult(x)}};` +
        '__rt.intercept({type:"MemberExpression",object:()=>new __rt.Identifier(()=>o),property:()=>new __rt.RValue("toString")}).value=function(){return __rt.coercionResult("a");};');
    assert.ok(refTransform("var o = { toString() { function inner() { return 1 } return inner() } };", C).code.includes(
        'toString:function toString(){function inner(){return 1;}return __rt.coercionResult(__rt.intercept({type:"CallExpression",callee:()=>new __rt.Identifier(()=>inner),arguments:()=>[]}).value);}'));
    assert.equal(count(refTransform("class A { [Symbol.toPrimitive](h) { return h } toString() { return 's' } }", C).code), 2);
});
test("coercionMethods: keys and positions", () => {
    const yes = ["var o = { 'toString': function () { return 1 } }", "var o = { ['valueOf']() { return 1 } }", "var o = { [Symbol.toPrimitive](h) { return 1 } }",
        "class A { static toString() { return 1 } }", "class A { toString = () => 1 }", "o['valueOf'] = () => 1", "o[Symbol.toPrimitive] = function () { return 1 }",
        "(o.toString) = () => 1", "class B extends A { m() { super.toString = () => 1 } }", "var o = { toString: (function () { return 1 }) }"];
    for (const src of yes) assert.equal(count(refTaintOnly(src, C).code), 1, src);
    const no = ["var o = { get toString() { return 1 } }", "var o = { [toString]() { return 1 } }", "var o = { [`toString`]() { return 1 } }",
        "var o = { [Symbol['toPrimitive']]() { return 1 } }", "class A { #toString() { return 1 } }", "o.toString += function () { return 1 }",
        "toString = function () { return 1 }", "function toString() { return 1 }", "var o = { toString: class { m() { return 1 } } }"];
    for (const src of no) assert.equal(count(refTaintOnly(src, C).code), 0, src);
    // Own returns only; `return;` stays.
    assert.equal(refTaintOnly("var o = { toString() { var f = function () { return 1 }; if (a) return; return 2 } }", C).code,
        "/* taintflow:transformed */var o={toString(){var f=function(){return 1};if(__rt.Flow.of(a).release())return;return __rt.coercionResult(2)}};");
});
test("coercionMethods: generated calls not instrumented, also without runtimeName", () => {
    const {code} = refTaintOnly("var o = { toJSON: () => a.b }; taintflow.y; taintflow.coercionResult.z;", {...S, options: {coercionMethods: true}});
    assert.ok(code.includes('toJSON:()=>taintflow.coercionResult(taintflow.intercept({type:"MemberExpression"'), code);
    assert.ok(code.includes('object:()=>new taintflow.Identifier(()=>taintflow),property:()=>new taintflow.RValue("y")'), code);
    assert.ok(code.includes('property:()=>new taintflow.RValue("z")'), code);
    // Off, false and absent: the plain output.
    const src = "var o = { toString() { return 1 } }";
    const plain = refTaintOnly(src, {...S, options: {runtimeName: "__rt"}}).code;
    assert.equal(refTaintOnly(src, {...S, options: {runtimeName: "__rt", coercionMethods: false}}).code, plain);
    assert.throws(() => refTaintOnly(src, {...S, options: {coercionMethods: 1}}), /coercionMethods must be a boolean/);
});
test("coercionMethods: with sourceMarkers the marker of an expression body goes inside the call", () => {
    const o = {...S, filename: "u.js", options: {runtimeName: "__rt", coercionMethods: true, sourceMarkers: {scriptId: "ID"}}};
    assert.ok(refTransform("var o = { toJSON: () => x }", o).code.includes("return __rt.coercionResult(/*tf:ID:18:25*/x)"));
    assert.ok(refTransform("var o = { toString() { return 1 } }", o).code.includes("toString(){/*tf:ID:10:33*/return __rt.coercionResult(1);}"));
    // Already transformed: nothing.
    assert.equal(count(refTaintOnly("/* taintflow:transformed */var o = { toString() { return 1 } };", o).code), 0);
});

// ---- dynamicImport ----
const DYN = {helper: "__dynImport", scriptUrl: "https://example.test/s.js"};
const D = {filename: "u.js", options: {runtimeName: "__rt", dynamicImport: DYN}};

test("dynamicImport: the vectors of the option", () => {
    assert.equal(refTransform("import('./a.js').then(f); import(u, {with: {type: 'json'}});", {...D, sourceType: "script"}).code,
        '/* taintflow:transformed */__rt.intercept({type:"CallExpression",callee:()=>__rt.intercept({type:"MemberExpression",object:()=>__rt.intercept({type:"CallExpression",callee:()=>new __rt.Identifier(()=>__dynImport),arguments:()=>[new __rt.RValue("./a.js"),new __rt.Identifier(()=>undefined),new __rt.RValue("https://example.test/s.js")]}),property:()=>new __rt.RValue("then")}),arguments:()=>[new __rt.Identifier(()=>f)]}).value;__rt.intercept({type:"CallExpression",callee:()=>new __rt.Identifier(()=>__dynImport),arguments:()=>[new __rt.Identifier(()=>u),new __rt.RValue({"with":{type:"json"}}),new __rt.RValue("https://example.test/s.js")]}).value;');
    // The module vector without `strict:true` (strict descriptions are another option).
    assert.equal(refTransform("import('./a.js', o); export {};", {...D, sourceType: "module"}).code,
        '/* taintflow:transformed */__rt.intercept({type:"CallExpression",callee:()=>new __rt.Identifier(()=>__dynImport),arguments:()=>[__rt.intercept({type:"CallExpression",callee:()=>__rt.intercept({type:"MemberExpression",object:()=>new __rt.RValue(import.meta),property:()=>new __rt.RValue("resolve")}),arguments:()=>[new __rt.RValue("./a.js")]}),new __rt.Identifier(()=>o)]}).value;export{};');
});
test("dynamicImport: arguments; also in a transformed program; markers stay on the call", () => {
    const pre = (src, sourceType) => refTransform(`/* taintflow:transformed */${src}`, {...D, sourceType}).code.slice(27);
    assert.equal(pre("import(u); import(u, o,); import(import('a'))", "script"),
        '__dynImport(u,undefined,"https://example.test/s.js");__dynImport(u,o,"https://example.test/s.js");' +
        '__dynImport(__dynImport("a",undefined,"https://example.test/s.js"),undefined,"https://example.test/s.js");');
    assert.equal(pre("import(u); import(u, o); export {}", "module"),
        "__dynImport(import.meta.resolve(u),undefined);__dynImport(import.meta.resolve(u),o);export{};");
    const {code} = refTransform("var g = () => import(a);", {...D, sourceType: "script",
        options: {...D.options, sourceMarkers: {scriptId: "ID"}}});
    assert.ok(code.includes('return/*tf:ID:8:23*/__rt.intercept({type:"CallExpression",callee:()=>new __rt.Identifier(()=>__dynImport)'), code);
});
test("dynamicImport: invalid options throw", () => {
    for (const d of ["x", {scriptUrl: "u"}, {helper: "1x", scriptUrl: "u"}, {helper: "class", scriptUrl: "u"},
        {helper: "eval", scriptUrl: "u"}, {helper: "h"}, {helper: "h", scriptUrl: 1}, {helper: "taintflow", scriptUrl: "u"}]) {
        assert.throws(() => refTaintOnly("import(a)", {...S, options: {dynamicImport: d}}), /reference: .*dynamicImport/, JSON.stringify(d));
    }
    assert.throws(() => refTaintOnly("import(a)", {...S, options: {runtimeName: "__rt", dynamicImport: {helper: "__rt", scriptUrl: "u"}}}),
        /is the runtime name/);
    // `taintflow` is fine with another runtime name.
    refTaintOnly("import(a)", {...S, options: {runtimeName: "__rt", dynamicImport: {helper: "taintflow", scriptUrl: "u"}}});
});
