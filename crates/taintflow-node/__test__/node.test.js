const test = require('node:test');
const assert = require('node:assert');
const { Worker } = require('node:worker_threads');
const { transform } = require('..');

const opts = { sourceType: 'script', filename: 'u.js' };

test('napi round-trip', () => {
  const r = transform('a.b', opts);
  assert.ok(r.code.startsWith('/* taintflow:transformed */'));
  assert.equal(JSON.parse(r.map).sources[0], 'u.js');
});

test('parse error is JS error', () => {
  assert.throws(() => transform('a b', { sourceType: 'script', filename: 'u' }), (e) => {
    assert.ok(e instanceof Error);
    assert.equal(e.code, 'Parse');
    assert.equal(typeof e.line, 'number');
    assert.equal(typeof e.column, 'number');
    return true;
  });
});

test('options: sourceMap false, wrapTryCatch, module', () => {
  const r = transform('export const a = 1;', { sourceType: 'module', filename: 'm.js', sourceMap: false, wrapTryCatch: true });
  assert.equal(r.map, null);
  assert.ok(r.code.startsWith('try {/* taintflow:transformed */'));
});

test('_lowering none keeps ES6', () => {
  const r = transform('let a = 1', { ...opts, _lowering: 'none' });
  assert.ok(r.code.includes('let '));
  assert.ok(!transform('let a = 1', opts).code.includes('let '));
});

test('internal panic is code Internal', () => {
  assert.throws(() => transform('f(...a)', { ...opts, _lowering: 'none' }), { code: 'Internal' });
});

test('works in worker_threads', async () => {
  const src = 'var x = a.b + c(d);';
  const main = transform(src, opts);
  const run = () => new Promise((resolve, reject) => {
    const w = new Worker(
      `const {parentPort,workerData}=require('worker_threads');
       const {transform}=require(workerData.mod);
       parentPort.postMessage(transform(workerData.src,{sourceType:'script',filename:'u.js'}));`,
      { eval: true, workerData: { mod: require.resolve('..'), src } });
    w.once('message', resolve); w.once('error', reject);
  });
  const [a, b] = await Promise.all([run(), run()]);
  assert.deepEqual(a, main);
  assert.deepEqual(b, main);
});

test('loads again in a new worker after the previous one exited', () => {
  // mimalloc v3 as the addon's global allocator crashed (SIGSEGV) the second
  // worker that loaded the addon; a separate process, so that the main thread
  // has not loaded it.
  const script = `
    const {Worker} = require('worker_threads');
    const code = "const {parentPort,workerData}=require('worker_threads');" +
      "const {transform}=require(workerData);" +
      "parentPort.postMessage(transform('var x = a.b;'.repeat(2000),{sourceType:'script',filename:'u.js'}).code.length);";
    (async () => {
      for (let i = 0; i < 3; i++) {
        await new Promise((res, rej) => {
          const w = new Worker(code, {eval: true, workerData: ${JSON.stringify(require.resolve('..'))}});
          w.once('error', rej); w.once('exit', res);
        });
      }
      console.log('ok');
    })();`;
  const r = require('node:child_process').spawnSync(process.execPath, ['-e', script], { encoding: 'utf8' });
  assert.equal(r.signal, null, r.stderr);
  assert.equal(r.status, 0, r.stderr);
  assert.equal(r.stdout.trim(), 'ok');
});

test('invalid arguments throw code Transform', () => {
  const bad = [
    [undefined, opts], [null, opts], [Buffer.from('a.b'), opts], [42, opts],
    ['a.b', undefined], ['a.b', null], ['a.b', 'script'],
    ['a.b', { filename: 'u.js' }], ['a.b', { sourceType: 'commonjs', filename: 'u.js' }],
    ['a.b', { sourceType: 'script' }], ['a.b', { sourceType: 'script', filename: 1 }],
    ['a.b', { ...opts, sourceMap: 'yes' }], ['a.b', { ...opts, wrapTryCatch: 1 }],
    ['a.b', { ...opts, _lowering: 'es6' }],
  ];
  for (const [src, o] of bad) {
    assert.throws(() => transform(src, o), (e) => {
      assert.ok(e instanceof Error);
      assert.equal(e.code, 'Transform', `${e.message}`);
      return true;
    }, `${typeof src} ${JSON.stringify(o)}`);
  }
});

test('runtimeName', () => {
  const r = transform('a.b(c); taintflow.x; __rt.y(d);', { ...opts, runtimeName: '__rt', sourceMap: false });
  assert.equal(r.code, '/* taintflow:transformed */__rt.intercept({type:"CallExpression",callee:()=>__rt.intercept({type:"MemberExpression",object:()=>new __rt.Identifier(()=>a),property:()=>new __rt.RValue("b")}),arguments:()=>[new __rt.Identifier(()=>c)]}).value;__rt.intercept({type:"MemberExpression",object:()=>new __rt.Identifier(()=>taintflow),property:()=>new __rt.RValue("x")}).value;__rt.y(d);');
  // undefined and null are the default.
  const v1 = transform('taintflow.x', opts).code;
  assert.ok(v1.includes('new taintflow.Identifier(()=>taintflow)'), v1);
  assert.equal(transform('taintflow.x', { ...opts, runtimeName: undefined }).code, v1);
  assert.equal(transform('taintflow.x', { ...opts, runtimeName: null }).code, v1);
  for (const [name, msg] of [['1x', 'invalid runtime name "1x": not an identifier'], ['let', 'invalid runtime name "let": a reserved word'],
    ['arguments', 'invalid runtime name "arguments": a global that cannot hold the runtime'],
    [1, 'options.runtimeName must be a string, got a number'], [{}, 'options.runtimeName must be a string, got an object']]) {
    assert.throws(() => transform('a.b', { ...opts, runtimeName: name }), (e) => {
      assert.equal(e.code, 'Transform');
      assert.equal(e.message, msg);
      return true;
    });
  }
});

test('values that are not JSON are described like the others', () => {
  for (const [o, msg] of [
    [{ runtimeName: () => 1 }, 'options.runtimeName must be a string, got a function'],
    [{ runtimeName: Symbol('x') }, 'options.runtimeName must be a string, got a symbol'],
    [{ runtimeName: NaN }, 'options.runtimeName must be a string, got a number'],
    [{ runtimeName: 10n }, 'options.runtimeName must be a string, got a bigint'],
    [{ sourceMap: NaN }, 'options.sourceMap must be a boolean, got a number'],
    [{ sourceType: 'commonjs' }, 'options.sourceType must be \'script\' or \'module\', got "commonjs"'],
    [{ filename: undefined }, 'options.filename must be a string, got nothing'],
  ]) {
    assert.throws(() => transform('a.b', { ...opts, ...o }), (e) => {
      assert.equal(e.code, 'Transform');
      assert.equal(e.message, msg);
      return true;
    }, msg);
  }
});

test('only own properties are read', () => {
  const v1 = transform('taintflow.x', opts).code;
  Object.prototype.runtimeName = '__evil';
  Object.prototype.sourceMap = 'yes';
  try {
    assert.equal(transform('taintflow.x', opts).code, v1);
    // Inherited job fields do not count either.
    assert.throws(() => transform('a', Object.create({ sourceType: 'script', filename: 'u.js' })), (e) => e.code === 'Transform');
  } finally {
    delete Object.prototype.runtimeName;
    delete Object.prototype.sourceMap;
  }
  // A class instance's own fields are read as usual.
  class O { constructor() { this.sourceType = 'script'; this.filename = 'u.js'; this.runtimeName = '__rt'; } }
  assert.ok(transform('a.b', new O()).code.includes('__rt.intercept('));
});

test('strictDescriptions', () => {
  const o = { ...opts, runtimeName: '__rt', sourceMap: false, strictDescriptions: true };
  assert.equal(transform("'use strict'; a.b = 1; delete a.c;", o).code,
    '/* taintflow:transformed */"use strict";__rt.intercept({type:"MemberExpression",object:()=>new __rt.Identifier(()=>a),property:()=>new __rt.RValue("b"),strict:true}).value=1;__rt.intercept({type:"UnaryExpression",operator:"delete",argument:()=>__rt.intercept({type:"MemberExpression",object:()=>new __rt.Identifier(()=>a),property:()=>new __rt.RValue("c"),strict:true}),strict:true}).value;');
  // false, undefined and null are the default.
  const v1 = transform("'use strict'; a.b = 1;", opts).code;
  assert.ok(!v1.includes('strict:true'), v1);
  for (const v of [false, undefined, null]) assert.equal(transform("'use strict'; a.b = 1;", { ...opts, strictDescriptions: v }).code, v1);
  for (const [v, got] of [[1, 'a number'], ['yes', '"yes"'], [{}, 'an object']]) {
    assert.throws(() => transform('a.b', { ...opts, strictDescriptions: v }), (e) => {
      assert.equal(e.code, 'Transform');
      assert.equal(e.message, `options.strictDescriptions must be a boolean, got ${got}`);
      return true;
    });
  }
});

test('strictDescriptions: a frozen object throws in strict code, as in the original', () => {
  const vm = require('node:vm');
  const { createRuntime } = require('./stub-runtime.js');
  const run = (code) => vm.runInNewContext(code, { __rt: createRuntime() });
  const src = 'var o = Object.freeze({ y: 1 }); o.x = 1; String(o.x);';
  const del = 'var o = Object.freeze({ y: 1 }); delete o.y; String(o.y);';
  const sloppy = { ...opts, runtimeName: '__rt', strictDescriptions: true, sourceMap: false };
  const module = { ...sloppy, sourceType: 'module' };
  // The original: strict code throws, sloppy code goes on.
  const typeError = (e) => e.name === 'TypeError';
  assert.throws(() => vm.runInNewContext(`'use strict'; ${src}`), typeError);
  assert.equal(vm.runInNewContext(src), 'undefined');
  // Through the output with the runtime.
  assert.throws(() => run(transform(src, module).code), (e) => typeError(e) && /read only/.test(e.message));
  assert.throws(() => run(transform(del, module).code), (e) => typeError(e) && /delete/.test(e.message));
  assert.throws(() => run(transform(`'use strict'; ${src}`, sloppy).code), typeError);
  assert.throws(() => run(transform(`class K { static k = (Object.freeze(o = {}), o.x = 1) } var o;`, sloppy).code), typeError);
  assert.equal(run(transform(src, sloppy).code), 'undefined');
  assert.equal(run(transform(del, sloppy).code), '1');
  // Without the option the runtime cannot know: no error.
  assert.equal(run(transform(src, { ...module, strictDescriptions: false }).code), 'undefined');
});

// Real strictness: at each site `S` an assignment to a frozen object (or a `delete` of
// one of its properties) runs once; it throws a TypeError exactly where the original is
// strict code. The output, run with the stub runtime, must throw exactly where the
// original does.
test('strictDescriptions: the output throws exactly where the original does', () => {
  const vm = require('node:vm');
  const { createRuntime } = require('./stub-runtime.js');
  const sloppy = [
    'S;',
    "'use strict'; S;",
    "'a'; 'use strict'; S;",
    "S; 'use strict';",
    "function f() { 'use strict'; S } f();",
    'function f() { S } f();',
    "function f() { 'use strict'; (() => { S })(); } f();",
    "function f() { 'use strict'; (function () { S })(); } f();",
    "function f() { 'use strict'; return function () { S } } f()();",
    "function f() { 'use strict'; return { m() { S } } } f().m();",
    "(() => { 'use strict'; S })();",
    '(() => { S })();',
    "var g = () => { 'use strict'; return () => { S } }; g()();",
    "!function () { 'use strict'; S }.call(this);",
    "!function () { 'use strict' }.call((S, this));",
    'class C { m() { S } } new C().m();',
    'class C { static m() { S } } C.m();',
    'class C { constructor() { S } } new C();',
    'class C { x = (S, 1) } new C();',
    'class C { static x = (S, 1) }',
    'class C { static { S } }',
    'class C extends (S, Object) {}',
    "class C { [(S, 'k')]() {} }",
    "class C { static [(S, 'k')] = 1 }",
    'class C { get g() { S; return 1 } } new C().g;',
    'class C { set s(v) { S } } new C().s = 1;',
    'class C { *g() { S; yield 1 } } new C().g().next();',
    'class C { m() { return () => { S } } } new C().m()();',
    'class C { m() { return function () { S } } } new C().m()();',
    'class C { m() { var { a, ...r } = { a: 1, b: 2 }; S } } new C().m();',
    'class C { m() { for (const v of [1]) { S } } } new C().m();',
    'class C { m(...a) { S } } new C().m(1);',
    'class B { constructor() { S } } class D extends B {} new D();',
    'class B {} class D extends B { constructor() { super(); S } } new D();',
    'class B {} class D extends B { m() { S } } new D().m();',
    'var C = class { m() { S } }; new C().m();',
    "var o = { m() { 'use strict'; S } }; o.m();",
    'var o = { m() { S } }; o.m();',
    "var o = { get g() { 'use strict'; S; return 1 } }; o.g;",
    "var o = { set s(v) { 'use strict'; S } }; o.s = 1;",
    "var o = { [(S, 'k')]() { 'use strict' } };",
    "var o = { [(S, 'k')]: function () { 'use strict' } };",
    "function* g() { 'use strict'; S; yield 1 } g().next();",
    'function* g() { S; yield 1 } g().next();',
    "function f(a) { 'use strict'; var [x, ...y] = a; S } f([1, 2]);",
    "'use strict'; class C { m() { S } } new C().m();",
    "'use strict'; var o = { [(S, 'k')]: 1 };",
  ];
  const modules = ['S;', 'function f() { S } f();', 'var o = { m() { S } }; o.m();', '(() => { S })();'];
  const sites = ['(R.n++, F.x = 1)', '(R.n++, delete F.y)', '(R.n++, F["x"] = 1)', '(R.n++, F.y += 1)'];
  const outcome = (code, extra) => {
    const ctx = { F: Object.freeze({ y: 1 }), R: { n: 0 }, ...extra };
    try {
      vm.runInNewContext(code, ctx);
      return `ok:${ctx.R.n}`;
    } catch (e) {
      return `${e.name}:${ctx.R.n}`;
    }
  };
  // Sites on strict literals themselves: the member is outside the literal (sloppy).
  const raw = [
    "0, function () { 'use strict' }.name = (R.n++, 1);",
    "0, function () { 'use strict' }['name'] = (R.n++, 1);",
    "0, function () { 'use strict' }.length = (R.n++, 1);",
    "0, function () { 'use strict' }.name += (R.n++, 'x');",
    '0, class { static m() {} }.m.name = (R.n++, 1);',
    '0, class { static m() {} }.m.length = (R.n++, 1);',
    "'use strict'; 0, function () {}.name = (R.n++, 1);",
  ];
  let strict = 0;
  for (const [templates, sourceType, sitesOf] of [[sloppy, 'script', sites], [modules, 'module', sites], [raw, 'script', ['']]]) {
    for (const t of templates) {
      for (const site of sitesOf) {
        const src = t.replace('S', site);
        // A module is strict code; the original runs as a strict script.
        const want = outcome(sourceType === 'module' ? `'use strict'; ${src}` : src);
        assert.match(want, /^(ok|TypeError):1$/, src);
        if (want.startsWith('TypeError')) strict++;
        const out = transform(src, { sourceType, filename: 'u.js', runtimeName: '__rt', strictDescriptions: true, sourceMap: false });
        assert.equal(outcome(out.code, { __rt: createRuntime() }), want, `${sourceType}: ${src}\n${out.code}`);
      }
    }
  }
  assert.ok(strict > 100, `${strict} strict sites`);
});

test('unknown option keys are ignored, null is the default', () => {
  const r = transform('a.b', { ...opts, someFutureOption: { x: [1] }, sourceMap: null, wrapTryCatch: null, _lowering: null });
  assert.deepEqual(r, transform('a.b', opts));
});

test('a caught panic prints nothing to stderr', () => {
  const script = `
    const {transform} = require(${JSON.stringify(require.resolve('..'))});
    for (let i = 0; i < 3; i++) {
      try { transform('f(...a)', {sourceType:'script', filename:'u.js', _lowering:'none'}); } catch (e) { if (e.code !== 'Internal') throw e; }
    }
    console.log('ok');`;
  const r = require('node:child_process').spawnSync(process.execPath, ['-e', script], { encoding: 'utf8' });
  assert.equal(r.status, 0, r.stderr);
  assert.equal(r.stdout.trim(), 'ok');
  assert.equal(r.stderr, '');
});

// Deeply nested input used to overflow the worker's stack, which kills the
// whole Node process (SIGSEGV); now it is a catchable error. A child process,
// so that a crash fails the test instead of the test runner.
test('too deeply nested input is an error, not a crash', () => {
  const script = `
    const {transform} = require(${JSON.stringify(require.resolve('..'))});
    const o = {sourceType:'script', filename:'u.js'};
    const cases = {
      chain_1mb: 'x=' + 'a+'.repeat(500000) + '1;',
      parens: '('.repeat(200000) + '1' + ')'.repeat(200000),
      brackets: 'x=' + '['.repeat(200000) + ']'.repeat(200000),
      functions: 'x=' + 'function(){return '.repeat(100000) + '1' + '}'.repeat(100000),
      ternaries: 'x=' + 'a?b:'.repeat(300000) + 'c',
      members: 'x=a' + '.b'.repeat(300000),
      kept_worker: '('.repeat(4000) + '1' + ')'.repeat(4000),
    };
    const out = {};
    for (const [k, src] of Object.entries(cases)) {
      try { transform(src, o); out[k] = 'ok'; } catch (e) { out[k] = e.code + ': ' + e.message; }
    }
    console.log(JSON.stringify(out));`;
  const r = require('node:child_process').spawnSync(process.execPath, ['-e', script], { encoding: 'utf8', maxBuffer: 1 << 24 });
  assert.equal(r.signal, null, r.stderr);
  assert.equal(r.status, 0, r.stderr);
  const out = JSON.parse(r.stdout);
  for (const k of ['chain_1mb', 'parens', 'brackets', 'functions', 'ternaries', 'members']) {
    assert.equal(out[k], 'Transform: input nesting too deep', k);
  }
  // 4000 levels of parentheses (8 KiB: the kept worker) are within the limit.
  assert.equal(out.kept_worker, 'ok');
});

// Top-level await: a call left un-intercepted because its arguments suspend
// must not get the interception of its callee as `this`.
test('TLA: this of a suspended call through an intercepted callee', () => {
  const fs = require('node:fs');
  const os = require('node:os');
  const path = require('node:path');
  const src = `"use strict";
    const o = { m() { return String(this); } };
    const f = () => function () { return String(this); };
    console.log((o.m || 0)(await 1));
    console.log(f()(await 1));
    console.log((0, o.m)(await 1));
    console.log(o.m(await 1) === String(o));
    console.log((o.m || 0)\`\${await 1}\`);`;
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'tf-tla-'));
  const run = (code) => {
    const file = path.join(dir, `m${Math.random().toString(36).slice(2)}.mjs`);
    fs.writeFileSync(file, code);
    const script = `require(${JSON.stringify(path.join(__dirname, 'fixtures', 'identity-runtime.js'))});
      import(${JSON.stringify(require('node:url').pathToFileURL(file).href)}).catch((e) => { console.log('THROW', e.message); });`;
    const r = require('node:child_process').spawnSync(process.execPath, ['-e', script], { encoding: 'utf8' });
    assert.equal(r.status, 0, r.stderr);
    return r.stdout;
  };
  const original = run(src);
  assert.equal(original, 'undefined\nundefined\nundefined\ntrue\nundefined\n');
  const out = transform(src, { sourceType: 'module', filename: 'm.mjs', sourceMap: false });
  assert.equal(run(out.code), original);
  fs.rmSync(dir, { recursive: true, force: true });
});
