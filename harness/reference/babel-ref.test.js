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
        '/* taintflow:transformed */__rt.intercept({type:"CallExpression",callee:()=>new __rt.Identifier(()=>__dynImport),arguments:()=>[new __rt.RValue("./a.js"),new __rt.Identifier(()=>o),__rt.intercept({type:"MemberExpression",object:()=>new __rt.RValue(import.meta),property:()=>new __rt.RValue("resolve")})]}).value;export{};');
});
test("dynamicImport: arguments; also in a transformed program; markers stay on the call", () => {
    const pre = (src, sourceType) => refTransform(`/* taintflow:transformed */${src}`, {...D, sourceType}).code.slice(27);
    assert.equal(pre("import(u); import(u, o,); import(import('a'))", "script"),
        '__dynImport(u,undefined,"https://example.test/s.js");__dynImport(u,o,"https://example.test/s.js");' +
        '__dynImport(__dynImport("a",undefined,"https://example.test/s.js"),undefined,"https://example.test/s.js");');
    assert.equal(pre("import(u); import(u, o); export {}", "module"),
        "__dynImport(u,undefined,import.meta.resolve);__dynImport(u,o,import.meta.resolve);export{};");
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

const DE = {runtimeName: "__rt", directEval: true};
const de = (src, sourceType = "script") => refTaintOnly(src, {sourceType, options: DE}).code.slice("/* taintflow:transformed */".length);

test("directEval: the vector of the option", () => {
    assert.equal(refTaintOnly("eval(a, b); eval(); function f(eval) { eval(x) } (0, eval)(y);", {...S, options: DE}).code,
        '/* taintflow:transformed */eval(__rt.prepareEval(a,b));eval();function f(eval){__rt.intercept({type:"CallExpression",callee:()=>new __rt.Identifier(()=>eval),arguments:()=>[new __rt.Identifier(()=>x)]}).value}__rt.intercept({type:"CallExpression",callee:()=>new __rt.RValue((0,eval)),arguments:()=>[new __rt.Identifier(()=>y)]}).value;');
    assert.equal(refTransform('function g() { var z = 1; return eval("z") }', {...S, filename: "u.js", options: DE}).code,
        '/* taintflow:transformed */function g(){var z=1;return eval(__rt.prepareEval("z"));}');
});
test("directEval: absent, false or null is the plugin as it is", () => {
    const src = "eval(a, b); eval(); (eval)(s);";
    const plain = refTaintOnly(src, {...S, options: {runtimeName: "__rt"}}).code;
    assert.ok(!plain.includes("prepareEval"));
    for (const v of [false, null]) assert.equal(refTaintOnly(src, {...S, options: {runtimeName: "__rt", directEval: v}}).code, plain);
    assert.throws(() => refTaintOnly(src, {...S, options: {directEval: "yes"}}), /invalid directEval/);
    assert.equal(refTaintOnly("eval(s)", {...S, options: {directEval: true}}).code, "/* taintflow:transformed */eval(taintflow.prepareEval(s));");
});
test("directEval: which calls are direct evals", () => {
    assert.equal(de("(eval)(s); ((eval))(s);"), "eval(__rt.prepareEval(s));eval(__rt.prepareEval(s));");
    assert.equal(de("eval(eval(s));"), "eval(__rt.prepareEval(eval(__rt.prepareEval(s))));");
    assert.equal(de("eval(...a); eval(s, ...a);"), "eval(__rt.prepareEval(...a));eval(__rt.prepareEval(s,...a));");
    assert.equal(de("eval(a.b, f(c));"),
        'eval(__rt.prepareEval(__rt.intercept({type:"MemberExpression",object:()=>new __rt.Identifier(()=>a),property:()=>new __rt.RValue("b")}).value,__rt.intercept({type:"CallExpression",callee:()=>new __rt.Identifier(()=>f),arguments:()=>[new __rt.Identifier(()=>c)]}).value));');
    assert.equal(de("if (eval(s)) {}"), "if(__rt.Flow.of(eval(__rt.prepareEval(s))).release()){}");
    assert.equal(de("eval(s)(t);"),
        '__rt.intercept({type:"CallExpression",callee:()=>new __rt.RValue(eval(__rt.prepareEval(s))),arguments:()=>[new __rt.Identifier(()=>t)]}).value;');
    for (const src of [
        "function f(eval) { return eval(s) }",
        "function f() { var eval = g; return eval(s) }",
        "try {} catch (eval) { eval(s) }",
        "var eval = g; eval(s);",
        "function eval() {} eval(s);",
        "var f = function eval() { eval(s) };",
        "(0, eval)(s)", "o.eval(s)", "window.eval(s)", "new eval(s)",
    ]) assert.ok(!de(src).includes("prepareEval"), src);
    assert.equal(de("function f(eval) {} eval(s);").split("eval(__rt.prepareEval(s))").length - 1, 1);
    // An optional call is lowered into a call of `(0, eval)` (indirect).
    const opt = refTransform("eval?.(s)", {...S, filename: "u.js", options: DE}).code;
    assert.ok(!opt.includes("prepareEval") && opt.includes("new __rt.RValue((0,eval))"), opt);
});
test("directEval: prepareEvalStrict in strict code; strictContext", () => {
    assert.equal(de("'use strict'; eval(s);"), '"use strict";eval(__rt.prepareEvalStrict(s));');
    assert.equal(de("function f() { 'use strict'; return eval(s) } eval(t);"),
        'function f(){"use strict";return eval(__rt.prepareEvalStrict(s))}eval(__rt.prepareEval(t));');
    assert.equal(de("class A { m() { return eval(s) } } eval(t);"), "class A{m(){return eval(__rt.prepareEvalStrict(s))}}eval(__rt.prepareEval(t));");
    assert.equal(de("eval(s);", "module"), "eval(__rt.prepareEvalStrict(s));");
    assert.equal(de("eval(s);"), "eval(__rt.prepareEval(s));");
    const lowered = refTransform("class A { m() { return eval(s) } static k = eval(t) } eval(u);", {...S, filename: "u.js", options: DE}).code;
    assert.equal(lowered.split("eval(__rt.prepareEvalStrict(").length - 1, 2, lowered);
    assert.ok(lowered.includes("eval(__rt.prepareEval(u))"), lowered);
    const ctx = {...DE, strictContext: true};
    assert.equal(refTaintOnly("eval(s); function f() { return eval(t) }", {...S, options: ctx}).code,
        "/* taintflow:transformed */eval(__rt.prepareEvalStrict(s));function f(){return eval(__rt.prepareEvalStrict(t))}");
    assert.equal(refTaintOnly("a.b = 1;", {...S, options: {runtimeName: "__rt", strictDescriptions: true, strictContext: true}}).code,
        `/* taintflow:transformed */__rt.intercept(${member("a", "b", true)}).value=1;`);
    // Alone it changes nothing.
    const src = "a.b = 1; eval(s);";
    assert.equal(refTaintOnly(src, {...S, options: {runtimeName: "__rt", strictContext: true}}).code, refTaintOnly(src, {...S, options: {runtimeName: "__rt"}}).code);
    assert.throws(() => refTaintOnly(src, {...S, options: {strictContext: 1}}), /invalid strictContext/);
});

test("strictContext: sloppy-only syntax is a syntax error", () => {
    for (const src of ["with (o) x;", "var a = 010;", "var s = '\\8';", "delete x;", "function f(a, a) {}",
        "var let = 1;", "var static = 1;", "var implements = 1;", "eval = 1;", "({eval} = o);"]) {
        for (const options of [{strictContext: true}, {runtimeName: "__rt", directEval: true, strictContext: true}]) {
            assert.throws(() => refTransform(src, {...S, filename: "s.js", options}), SyntaxError, src);
            assert.throws(() => refTaintOnly(src, {...S, options}), SyntaxError, src);
        }
        refTransform(src, {...S, filename: "s.js", options: {strictContext: false}});
    }
    const src = "var s = '\\0'; delete o.x; function f(a, b) { return a + b }";
    assert.equal(refTransform(src, {...S, filename: "s.js", options: {strictContext: true}}).code,
        refTransform(src, {...S, filename: "s.js", options: {}}).code);
});

test("assignLocation: the vector, compound and bound forms", () => {
    const AL = {runtimeName: "__rt", assignLocation: true};
    const al = (src, sourceType = "script") => refTaintOnly(src, {sourceType, options: AL}).code.replace("/* taintflow:transformed */", "");
    assert.equal(al("location = u; location += '#x'; function g(location) { location = 1 } window.location = v;"),
        '__rt.assignLocation(u);__rt.assignLocation(__rt.intercept({type:"BinaryExpression",operator:"+",left:()=>new __rt.Identifier(()=>location),right:()=>new __rt.RValue("#x")}).value);' +
        'function g(location){location=1}' + `__rt.intercept(${member("window", "location")}).value=v;`);
    assert.equal(al("a = location = x;"), "a=__rt.assignLocation(x);");
    assert.equal(al("location = await x;", "module"), "__rt.assignLocation(await x);");
    for (const src of ["function f() { var location; location = 1 }", "[location] = a;", "location++;", "for (location in o);", "location ||= x;", "location.href = x;"]) {
        assert.ok(!al(src).includes("assignLocation"), src);
    }
    // Through ES5 lowering destructuring, for-of and `**=` become plain assignments.
    const full = refTransform("[location] = a; for (location of o); location **= 2;", {...S, filename: "u.js", options: AL}).code;
    assert.equal(full.split("__rt.assignLocation(").length - 1, 3, full);
    // The default runtime name; off by default; type check.
    assert.equal(refTaintOnly("location = u", {...S, options: {assignLocation: true}}).code, "/* taintflow:transformed */taintflow.assignLocation(u);");
    assert.equal(refTaintOnly("location = u", {...S, options: {runtimeName: "__rt"}}).code, "/* taintflow:transformed */location=u;");
    assert.throws(() => refTaintOnly("location = u", {...S, options: {assignLocation: "yes"}}), /invalid assignLocation/);
});

test("forIn: the vectors, labels, heads, names; ES5 output keeps only the temporaries as const", () => {
    const {es5Check} = require("../lib/es5check.js");
    const FI = {runtimeName: "__rt", forIn: true};
    const fi = (src, options = FI) => refTaintOnly(src, {...S, options}).code.replace("/* taintflow:transformed */", "");
    const shape = (right, labels, left, body) =>
        `{const _tfForInObject=${right};${labels}for(const _tfForInKey in __rt.forInObject(_tfForInObject)){${left};{${body}}}}`;
    const KEY = "__rt.forInKey(_tfForInObject,_tfForInKey)";
    assert.equal(fi("for (var k in o) f(k);"),
        shape("o", "", `var k=${KEY}`, '__rt.intercept({type:"CallExpression",callee:()=>new __rt.Identifier(()=>f),arguments:()=>[new __rt.Identifier(()=>k)]}).value'));
    assert.equal(fi("lbl: for (const k in o) { continue lbl }"), shape("o", "lbl:", `const k=${KEY}`, "continue lbl"));
    assert.equal(fi("for (x.y in o);"), shape("o", "", `__rt.intercept(${member("x", "y")}).value=${KEY}`, ""));
    assert.equal(fi("for (let [a, b] in o) g(a)"),
        shape("o", "", `let[a,b]=${KEY}`, '__rt.intercept({type:"CallExpression",callee:()=>new __rt.Identifier(()=>g),arguments:()=>[new __rt.Identifier(()=>a)]}).value'));
    assert.equal(fi("a: b: for (k in o) { if (k) continue a; break b }"),
        shape("o", "a:b:", `k=${KEY}`, "if(__rt.Flow.of(k).release())continue a;break b"));
    assert.equal(fi("for (var k = 1 in o);"), `{var k=1;${shape("o", "", `var k=${KEY}`, "").slice(1)}`);
    assert.equal(fi("var _tfForInObject; for (k in o);"),
        `var _tfForInObject;${shape("o", "", `k=${KEY}`, "").replace(/_tfForInObject\b/g, "_tfForInObject2")}`);
    assert.equal(fi("for (location in o);", {...FI, assignLocation: true}), shape("o", "", `__rt.assignLocation(${KEY})`, ""));
    assert.equal(fi("for (location in o);"), shape("o", "", `location=${KEY}`, ""));
    // TDZ of lexical heads in RIGHT.
    assert.equal(fi("for (let k in k);"), `{const _tfForInObject=k;let k;for(const _tfForInKey in __rt.forInObject(_tfForInObject)){let k=${KEY};{}}}`);
    assert.match(fi("for (const [a, {b, c: [d = e]}, ...f] in g(a, d, x, {b: 1}));"), /\.value;let a,d;for\(/);
    assert.ok(!fi("for (var k in k);").includes("let "));
    // Inner loops first (on exit).
    assert.match(fi("for (a in o) for (b in p);"), /^\{const _tfForInObject2=o;.*\{const _tfForInObject=p;/);
    // ES5: `const` only for the temporaries; generators too (through the keys helper).
    const full = refTransform("for (let k in o) f(() => k); function* g(o) { for (var k in o) yield k }", {...S, filename: "u.js", options: FI}).code;
    const c = es5Check(require("acorn").parse(full, {ecmaVersion: "latest"}), "__rt");
    assert.deepEqual(c.forbidden, {}, full);
    assert.ok(c.info["for-in const"] >= 4, JSON.stringify(c.info));
    // Default runtime name, off by default, type check.
    assert.equal(refTaintOnly("for (k in o);", {...S, options: {forIn: true}}).code.replace("/* taintflow:transformed */", ""),
        shape("o", "", `k=${KEY}`, "").replace(/__rt\./g, "taintflow."));
    assert.equal(fi("for (k in o);", {runtimeName: "__rt"}), "for(k in o);");
    assert.throws(() => fi("for (k in o);", {forIn: 1}), /invalid forIn/);
});

test("assignLocation: a top-level var location of a classic script is the global", () => {
    // By default (eval code, function bodies, modules parsed as scripts) it is a binding.
    for (const src of ["var location = u;", "var location; location = x;", "'use strict'; var location; location = x;"]) {
        assert.ok(!refTaintOnly(src, {...S, options: {runtimeName: "__rt", assignLocation: true}}).code.includes("assignLocation"), src);
    }
    assert.throws(() => refTaintOnly("a", {...S, options: {classicScript: 1}}), /invalid classicScript/);
    const AL = {runtimeName: "__rt", assignLocation: true, classicScript: true};
    const al = (src, sourceType = "script", options = AL) => refTaintOnly(src, {sourceType, options}).code.replace("/* taintflow:transformed */", "");
    assert.equal(al("var location = u;"), "__rt.assignLocation(u);");
    assert.equal(al("var a = 1, location = u, b = location;"), "var a=1;__rt.assignLocation(u);var b=location;");
    assert.equal(al("var location; location = x;"), "__rt.assignLocation(x);");
    assert.equal(al("if (c) var location = u;"), "if(__rt.Flow.of(c).release()){__rt.assignLocation(u)}");
    assert.equal(al("l: { var location = u }"), "l:{__rt.assignLocation(u)}");
    assert.equal(al("for (var location = u; c;);"), "for(__rt.assignLocation(u);__rt.Flow.of(c).release(););");
    assert.equal(al("for (var a = 1, location = u; c;);"), "for(var a=1,location=u;__rt.Flow.of(c).release(););");
    assert.equal(al("for (var location in o);"), "for(var location in o);");
    assert.equal(al("for (var location = u in o);", "script", {...AL, forIn: true}),
        "{__rt.assignLocation(u);const _tfForInObject=o;for(const _tfForInKey in __rt.forInObject(_tfForInObject)){__rt.assignLocation(__rt.forInKey(_tfForInObject,_tfForInKey));{}}}");
    // Bindings: in a function, in a module, a top-level function, a catch parameter.
    assert.equal(al("function f() { var location = 1; location = 2 }"), "function f(){var location=1;location=2}");
    assert.equal(al("var location = u; location = 1;", "module"), "var location=u;location=1;");
    assert.equal(al("function location() {} location = 1;"), "function location(){}location=1;");
    assert.equal(al("try {} catch (location) { var location = 2 } location = 3;"), "try{}catch(location){var location=2}location=3;");
    assert.equal(al("var location = u;", "script", {runtimeName: "__rt"}), "var location=u;");
});

// ---- lowering ----
const vm = require("node:vm");
const acorn = require("acorn");
const {es5Check, allowedBy} = require("../lib/es5check.js");
const BS = {runtimeName: "__rt", lowering: {exclude: ["block-scoping"]}};

/** Runs lowered code (taint pass included) in a fresh context with an identity `__rt`. */
async function runRef(src, options = BS) {
    const {code} = refTransform(src, {sourceType: "script", filename: "u.js", options});
    const log = [];
    const ctx = vm.createContext({console: {log: (...a) => log.push(a.join(" "))}});
    vm.runInContext(`globalThis.__rt = {
        intercept(n) { throw new Error("not instrumented here"); },
        Identifier: class { constructor(f) { this.f = f; } }, RValue: class { constructor(v) { this.v = v; } },
        Flow: {of: (v) => ({release: () => v})}};`, ctx);
    vm.runInContext(code, ctx);
    if (ctx.done) await ctx.done;
    return {log: log.join("\n"), ctx, code};
}

test("lowering.exclude block-scoping: let/const and classes kept", () => {
    const {code} = refTransform("let a = 1; const b = () => a; { let a = 2; } class K {}", {sourceType: "script", filename: "u.js", options: BS});
    assert.ok(code.includes("let a=1;const b=function b(){return a};{let a=2;}"), code);
    assert.ok(code.includes("let K=/*#__PURE__*/"), code);
    assert.deepEqual(referenceOptions(BS), BS);
    assert.throws(() => refTransform("a", {sourceType: "script", filename: "u.js", options: {lowering: {exclude: ["transform-function-name"]}}}), /not implemented/);
});

test("lowering.exclude block-scoping: generator and async bodies are block scoped", async () => {
    // Without the generator body scoping the first one fails ("t is not a function").
    const shadow = "var x = true; async function f(e, t) { if (x) { let t = 1 } return t() } var done = f(0, () => 7).then((v) => console.log(v));";
    const gen = "function* g() { const fs = []; for (let i = 0; i < 3; i++) { fs.push(() => i); yield } return fs }" +
        "var it = g(), s; while (!(s = it.next()).done); console.log(s.value.map((f) => f()).join());";
    const nested = "function* g() { for (let i = 0; i < 2; i++) { yield function () { let r = []; for (let j = 0; j < 2; j++) r.push(() => i + j); return r; } } }" +
        "console.log([...g()].map((f) => f().map((h) => h()).join()).join('|'));";
    // `__rt.intercept` throws: run the lowering alone (no instrumentation) by marking the input as transformed.
    const M = "/* taintflow:transformed */";
    assert.equal((await runRef(M + shadow)).log, "7");
    assert.equal((await runRef(M + gen)).log, "0,1,2");
    const n = await runRef(M + nested);
    assert.equal(n.log, "0,1|1,2");
    // The nested ordinary function keeps its `let`.
    assert.ok(/let r=\[\];for\(let j=0;/.test(n.code), n.code);
});

test("es5Check: let/const allowed only with block-scoping excluded", () => {
    const ast = acorn.parse("let a = 1; const b = 2; var c;", {ecmaVersion: "latest"});
    assert.deepEqual(es5Check(ast, "taintflow").forbidden, {"VariableDeclaration(let)": 1, "VariableDeclaration(const)": 1});
    const allowed = es5Check(ast, "taintflow", allowedBy(BS));
    assert.deepEqual(allowed.forbidden, {});
    assert.deepEqual(allowed.info, {"VariableDeclaration(let)": 1, "VariableDeclaration(const)": 1});
    assert.deepEqual(allowedBy({}), {lexical: false});
    const using = acorn.parse("{ using x = y; }", {ecmaVersion: "latest"});
    assert.deepEqual(es5Check(using, "taintflow", allowedBy(BS)).forbidden, {"VariableDeclaration(using)": 1});
});

test("lowering.exclude function-name: functions stay anonymous, names inferred", async () => {
    const FN = {runtimeName: "__rt", lowering: {exclude: ["function-name"]}};
    const ref = (src, options) => refTransform(src, {sourceType: "script", filename: "u.js", options}).code;
    const M = "/* taintflow:transformed */";
    assert.equal(ref("var f = function () { return f };", FN), M + "var f=function(){return f;};");
    // With the plugin, the outer binding is renamed and the function named.
    assert.equal(ref("var f = function () { return f };", {runtimeName: "__rt"}), M + "var _f=function f(){return _f;};");
    const both = {runtimeName: "__rt", lowering: {exclude: ["block-scoping", "function-name"]}};
    assert.ok(ref("let a = 1; const b = () => a; var o = {m() {}};", both).startsWith(M + "let a=1;const b=function(){return a};var o={m:function(){}};"));
    const src = "var g = function () { return g }; var a = () => a; var o = {m() { return typeof m }, k: function () {}};" +
        "console.log(g.name, g() === g, a.name, o.m.name, o.m(), o.k.name);";
    for (const options of [FN, both]) assert.equal((await runRef(M + src, options)).log, "g true a m undefined k");
    // Babel's regenerator names an anonymous generator function after a temporary.
    assert.match((await runRef(M + "var r = function* () {}; console.log(r.name);", FN)).log, /^_callee\d*$/);
});

test("lowering.exclude reserved-words: ES3-only reserved words keep their names", async () => {
    const RW = {runtimeName: "__rt", lowering: {exclude: ["reserved-words"]}};
    const all = {runtimeName: "__rt", lowering: {exclude: ["block-scoping", "function-name", "reserved-words"]}};
    const M = "/* taintflow:transformed */";
    // Marked as transformed: the lowering alone.
    const ref = (src, options) => refTransform(src, {sourceType: "script", filename: "u.js", options}).code;
    assert.equal(ref(M + "function double() {} var int = 1; o.byte = int;", RW), M + 'function double(){}var int=1;o["byte"]=int;');
    // With the plugin the bindings are renamed (property names are not).
    assert.equal(ref(M + "function double() {} var int = 1; o.byte = int;", {runtimeName: "__rt"}), M + 'function _double(){}var _int=1;o["byte"]=_int;');
    assert.deepEqual(referenceOptions(all), all);
    // Globals the source declares are visible under their own names.
    const src = 'var int = 1; function double(x) { var char = x; return char * 2 } let long = 3;' +
        'console.log(new Function("return int + double(2)")(), typeof globalThis.double, eval("int"));';
    for (const options of [RW, all]) assert.equal((await runRef(M + src, options)).log, "5 function 1");
    // With the plugin `new Function` sees no `int`.
    await assert.rejects(runRef(M + src, {runtimeName: "__rt"}), /int is not defined/);
});

// ---- helperSuffix ----
const {topLevelNames, isolationCheck} = require("../lib/isolation.js");
const topNames = (code) => [...topLevelNames(acorn.parse(code, {ecmaVersion: "latest"}))].map(([n, k]) => `${[...k].join("+")} ${n}`);

test("helperSuffix: the vectors of the option", () => {
    const o = {runtimeName: "__rt", helperSuffix: "$sfx"};
    const ref = (src, options = o) => refTransform(src, {sourceType: "script", filename: "u.js", options}).code;
    const v1 = ref("var {a, ...rest} = o; function q({b, ...c}) { return c } var t = String.raw`x`;");
    assert.deepEqual(topNames(v1).sort(), ["function _objectWithoutProperties$sfx", "function _objectWithoutPropertiesLoose$sfx",
        "function _taggedTemplateLiteral$sfx", "function q", "var _excluded$sfx", "var _o$sfx", "var _templateObject$sfx",
        "var a", "var rest", "var t"]);
    assert.ok(v1.includes('var _excluded$sfx=["b"]'), v1);
    const v2 = ref("const _excluded = 1; function f({k, ...r}) { return r }", {...o, lowering: {exclude: ["block-scoping"]}});
    assert.ok(v2.includes("const _excluded=1;") && v2.includes('var _excluded2$sfx=["k"]'), v2);
    // `_t<n>`-like temporaries of the assignment transform are suffixed too.
    const v3 = refTaintOnly("var f = function () { return this }; a.b += 1;", {...S, options: o}).code;
    assert.ok(v3.startsWith("/* taintflow:transformed */var _a$sfx;") && v3.includes("_a$sfx=a"), v3);
    // Modules: ignored.
    const m = "class A {} export {A};";
    assert.equal(refTransform(m, {sourceType: "module", filename: "u.js", options: o}).code,
        refTransform(m, {sourceType: "module", filename: "u.js", options: {runtimeName: "__rt"}}).code);
    for (const s of ["", "a-b", 1, "$h.1"]) assert.throws(() => ref("a", {helperSuffix: s}), /invalid helperSuffix/);
    assert.deepEqual(referenceOptions(o), o);
});

test("helperSuffix: two scripts and the same script twice in one context", () => {
    const M = "/* taintflow:transformed */";
    const all = {runtimeName: "__rt", lowering: {exclude: ["block-scoping", "function-name", "reserved-words"]}};
    const out = (src, helperSuffix) => refTransform(M + src, {sourceType: "script", filename: "u.js", options: {...all, helperSuffix}}).code;
    const a = "var s = () => [1, 2]; const [x1, y1] = s(); var {p, ...ra} = {p: 1, q: 2}; var ta = () => String.raw`A${x1}`;";
    const b = "var s = () => [3, 4]; const [x2, y2] = s(); var {k, ...rb} = {k: 1, m: 3}; var tb = () => String.raw`B${x2}`;";
    const ctx = vm.createContext({});
    vm.runInContext(out(a, "$h1"), ctx);
    vm.runInContext(out(b, "$h2"), ctx);
    assert.equal(vm.runInContext("[x1 + y1, x2 + y2, JSON.stringify(ra), JSON.stringify(rb), ta(), tb()].join()", ctx), '3,7,{"q":2},{"m":3},A1,B3');
    // Without the suffix the second `const _s` throws.
    const plain = vm.createContext({});
    vm.runInContext(out(a), plain);
    assert.throws(() => vm.runInContext(out(b), plain), /Identifier '_s' has already been declared/);
    // The same script twice.
    const twice = "var n = (typeof n === 'number' ? n : 0) + 1; var {p, ...r} = {p: 1, q: n}; for (var [i] of [[n]]) {} var t = String.raw`${i}`;";
    const c2 = vm.createContext({});
    vm.runInContext(out(twice, "$h1"), c2);
    vm.runInContext(out(twice, "$h1"), c2);
    assert.equal(vm.runInContext("[n, r.q, t].join()", c2), "2,2,2");
});

test("isolationCheck: what it reports", () => {
    const p = (c) => acorn.parse(c, {ecmaVersion: "latest"});
    assert.equal(isolationCheck(p("var a; { function g() {} }"), p("var a, _t$h; var g; function _h$h() { _h$h() }"), p("var a, _t; var g; function _h() { _h() }"), "$h"), null);
    assert.deepEqual(isolationCheck(p("var a;"), p("var a, _t$h; function _h$h() { _h() }"), p("var a, _t; function _h() { _h() }"), "$h"), {error: "reference not renamed", names: ["_h"]});
    assert.deepEqual(isolationCheck(p("var a;"), p("var a, _t;"), p("var a, _t;"), "$h"), {error: "generated top-level binding without the suffix", names: ["_t"]});
    assert.deepEqual(isolationCheck(p("var a;"), p("const _x$h = 1"), p("const _x = 1"), "$h"), {error: "top-level const of generated bindings only", names: ["_x$h"]});
    assert.deepEqual(isolationCheck(p("var a;"), p("var a$h;"), p("var a;"), "$h"), {error: "source top-level binding renamed", names: ["a"]});
});

test("helperSuffix: with eval in the source, hoisted block bindings keep their names", () => {
    const o = {runtimeName: "__rt", helperSuffix: "$h"};
    const ref = (src) => refTransform(src, {sourceType: "script", filename: "u.js", options: o}).code;
    assert.ok(ref('{ let i = 1; eval("i") } class A {}').includes("{var i=1;"));
    assert.ok(ref('{ let i = 1; eval("i") } class A {}').includes("function _classCallCheck$h("));
    assert.ok(ref("{ let i = 1; f(i) }").includes("{var i$h=1;"));
    const p = (c) => acorn.parse(c, {ecmaVersion: "latest"});
    assert.equal(isolationCheck(p("{ let i; eval('i') }"), p("{ var i; }"), p("{ var i; }"), "$h", "{ let i; eval('i') }"), null);
    assert.deepEqual(isolationCheck(p("{ let i; }"), p("{ var i; }"), p("{ var i; }"), "$h", "{ let i; }"), {error: "generated top-level binding without the suffix", names: ["i"]});
});
