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
