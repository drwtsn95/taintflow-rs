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

test('sourceMarkers', () => {
  const src = "var s = '😀'; function f(a) { return a }\nvar g = (x) => x * 2; class C { m() {} }";
  const r = transform(src, { ...opts, sourceMarkers: { scriptId: 'ID' }, sourceMap: false });
  const ms = [...r.code.matchAll(/\/\*tf:ID:(\d+):(\d+)\*\//g)].map((m) => src.slice(+m[1], +m[2])).sort();
  assert.deepEqual(ms, ['(x) => x * 2', 'class C { m() {} }', 'function f(a) { return a }', 'm() {}']);
  // Absent, undefined and null: no markers, the v1 output.
  const v1 = transform(src, opts).code;
  assert.ok(!v1.includes('/*tf:'));
  assert.equal(transform(src, { ...opts, sourceMarkers: undefined }).code, v1);
  assert.equal(transform(src, { ...opts, sourceMarkers: null }).code, v1);
  for (const [o, msg] of [
    [{ scriptId: 'a:b' }, 'invalid sourceMarkers.scriptId "a:b": must be 1 to 64 of A-Z, a-z, 0-9, \'_\', \'-\''],
    [{}, 'options.sourceMarkers.scriptId must be a string, got nothing'],
    [{ scriptId: 7 }, 'options.sourceMarkers.scriptId must be a string, got a number'],
    ['ID', 'options.sourceMarkers must be an object, got "ID"'],
  ]) {
    assert.throws(() => transform('a.b', { ...opts, sourceMarkers: o }), (e) => {
      assert.equal(e.code, 'Transform');
      assert.equal(e.message, msg);
      return true;
    });
  }
});

test('sourceMarkers: toString of the original function through the marker', () => {
  const vm = require('node:vm');
  const fs = require('node:fs');
  const path = require('node:path');
  const src = "var t = '𝒳'; function f() { return '😀' } var g = async (x) => { await x }; var h = (y) => ({ y });\n" +
    'class A { constructor(v) { this.v = v } static s() {} get p() { return 1 } } class B extends A {} class E { constructor() {} }\n' +
    'var o = { m() {}, *gen() {}, set q(v) {} }; function d(a = () => 1, { b } = {}) { return a }';
  const { code } = transform(src, { ...opts, sourceMarkers: { scriptId: 'ID' }, sourceMap: false });
  const orig = vm.createContext({});
  vm.runInContext(src + ';this.A=A;this.B=B;this.E=E', orig);
  const inst = vm.createContext({});
  vm.runInContext(fs.readFileSync(path.join(__dirname, 'fixtures', 'identity-runtime.js'), 'utf8'), inst);
  vm.runInContext(code + ';this.A=A;this.B=B;this.E=E', inst);
  const get = (ctx, p) => vm.runInContext(p, ctx);
  const paths = ['f', 'g', 'h', 'A', 'B', 'E', 'A.s', 'Object.getOwnPropertyDescriptor(A.prototype, "p").get',
    'o.m', 'o.gen', 'Object.getOwnPropertyDescriptor(o, "q").set', 'd'];
  for (const p of paths) {
    const m = /\/\*tf:ID:(\d+):(\d+)\*\//.exec(Function.prototype.toString.call(get(inst, p)));
    assert.ok(m, `${p}: no marker`);
    assert.equal(src.slice(+m[1], +m[2]), Function.prototype.toString.call(get(orig, p)), p);
  }
  // Behaviour is unchanged.
  assert.equal(get(inst, 'new B(3).v'), 3);
  assert.equal(get(inst, 'f()'), '😀');
});

test('coercionMethods: options', () => {
  const src = 'var o = { toString() { return 1 } }';
  const v1 = transform(src, { ...opts, runtimeName: '__rt' }).code;
  assert.ok(!v1.includes('coercionResult'));
  for (const v of [undefined, null, false]) assert.equal(transform(src, { ...opts, runtimeName: '__rt', coercionMethods: v }).code, v1);
  assert.ok(transform(src, { ...opts, runtimeName: '__rt', coercionMethods: true }).code.includes('return __rt.coercionResult(1)'));
  assert.throws(() => transform(src, { ...opts, coercionMethods: 'yes' }), (e) => {
    assert.equal(e.code, 'Transform');
    assert.equal(e.message, 'options.coercionMethods must be a boolean, got "yes"');
    return true;
  });
});

// The identity runtime under `__rt`, where reading a property `secret` gives a
// taint wrapper (an object), and `release`/`coercionResult` give the plain value back.
const TAINT_RUNTIME = `
class Tainted { constructor(v) { this.v = v; } }
const plain = (v) => (v instanceof Tainted ? v.v : v);
const base = taintflow.intercept;
taintflow.intercept = (n) => {
  const r = base(n);
  if (n.type !== 'MemberExpression' || n.property().value !== 'secret') return r;
  return { get value() { const v = r.value; return v instanceof Tainted ? v : new Tainted(v); }, set value(x) { r.value = x; } };
};
taintflow.Flow = { of: (v) => ({ release: () => plain(v) }) };
taintflow.coercionResult = (v) => taintflow.Flow.of(v).release();
globalThis.__rt = taintflow;`;

test('coercionMethods: conversions of objects whose methods return tainted values', () => {
  const vm = require('node:vm');
  const fs = require('node:fs');
  const path = require('node:path');
  const src = `
    var o = { secret: 'v', toString() { return this.secret } };
    var p = { secret: 2, valueOf: function () { return this.secret } };
    var j = { secret: 'j', toJSON: () => j.secret };
    class A { constructor() { this.secret = 'a' } [Symbol.toPrimitive](hint) { return this.secret } toString() { return this.secret } }
    var q = { secret: 'q' }; q.toString = function () { return this.secret };
    class B { secret = 'b'; toJSON = () => this.secret }
    var results = [String(o), \`\${o}\`, '' + o, o + 1, p + 1, p * 3, \`\${p}\`, JSON.stringify({ j }), JSON.stringify(j),
      String(new A()), \`\${new A()}\`, new A() + '', +({ secret: '5', valueOf() { return this.secret } }), String(q), q + '!',
      JSON.stringify([new B()])];`;
  const orig = vm.createContext({});
  vm.runInContext(src, orig);
  const want = vm.runInContext('JSON.stringify(results)', orig);
  const run = (coercionMethods) => {
    const { code } = transform(src, { ...opts, runtimeName: '__rt', coercionMethods, sourceMap: false });
    const ctx = vm.createContext({});
    vm.runInContext(fs.readFileSync(path.join(__dirname, 'fixtures', 'identity-runtime.js'), 'utf8') + TAINT_RUNTIME, ctx);
    vm.runInContext(code, ctx);
    return vm.runInContext('JSON.stringify(results)', ctx);
  };
  assert.equal(run(true), want);
  // Without the option the wrappers reach the engine.
  assert.throws(() => run(false), /Cannot convert object to primitive value/);
});

test('dynamicImport: options', () => {
  const src = "import('./a.js')";
  const v1 = transform(src, { ...opts, runtimeName: '__rt' }).code;
  assert.equal(v1, '/* taintflow:transformed */import("./a.js");');
  for (const v of [undefined, null]) assert.equal(transform(src, { ...opts, runtimeName: '__rt', dynamicImport: v }).code, v1);
  const dynamicImport = { helper: '__dyn', scriptUrl: 'https://example.test/s.js' };
  assert.ok(transform(src, { ...opts, runtimeName: '__rt', dynamicImport }).code.includes(
    'callee:()=>new __rt.Identifier(()=>__dyn),arguments:()=>[new __rt.RValue("./a.js"),new __rt.Identifier(()=>undefined),new __rt.RValue("https://example.test/s.js")]'));
  for (const [o, msg] of [
    [{ dynamicImport: 'x' }, 'options.dynamicImport must be an object, got "x"'],
    [{ dynamicImport: { scriptUrl: 'u' } }, 'options.dynamicImport.helper must be a string, got nothing'],
    [{ dynamicImport: { helper: '__dyn', scriptUrl: 1 } }, 'options.dynamicImport.scriptUrl must be a string, got a number'],
    [{ dynamicImport: { helper: 'eval', scriptUrl: 'u' } }, 'invalid dynamic import helper "eval": a global that cannot hold the helper'],
  ]) {
    assert.throws(() => transform(src, { ...opts, ...o }), (e) => {
      assert.equal(e.code, 'Transform');
      assert.equal(e.message, msg);
      return true;
    }, msg);
  }
});

// The dynamic-import helper of the runtime contract: `spec` released and converted with
// `String()`; in a script (`base` a URL) a specifier `./x`, `../x` or `/x` is resolved
// against it, in a module (`base` the module's `import.meta.resolve`) every specifier goes
// through the resolver; a throw in conversion or resolution is a rejected promise, as with
// `import()`; then `import(spec)` or `import(spec, opts)`. Here the import itself is
// recorded instead.
const DYN_HELPER = `
globalThis.calls = [];
globalThis.__dyn = function (spec, opts, base) {
  try {
    spec = String(__rt.Flow.of(spec).release());
    if (typeof base === 'function') spec = base(spec);
    else if (base !== undefined && /^(\\.{1,2})?\\//.test(spec)) spec = new URL(spec, base).href;
  } catch (e) {
    return Promise.reject(e);
  }
  calls.push({ spec, opts: opts === undefined ? 'none' : opts, n: arguments.length });
  return Promise.resolve({ spec });
};`;

test('dynamicImport: script calls reach the helper with the resolved specifier', async () => {
  const vm = require('node:vm');
  const fs = require('node:fs');
  const path = require('node:path');
  const src = `
    var p1 = import('./a.js');
    var p2 = import('../b.json', { with: { type: 'json' } });
    var s = { secret: '/c.js' };
    var p3 = (function () { return import(s.secret) })();
    var p4 = import('https://cdn.test/d.js',);
    var p5 = import('bare');
    var names = [];
    p1.then(function (m) { names.push(m.spec) });`;
  const { code } = transform(src, { ...opts, runtimeName: '__rt', sourceMap: false,
    dynamicImport: { helper: '__dyn', scriptUrl: 'https://example.test/dir/s.js' } });
  const ctx = vm.createContext({ URL });
  vm.runInContext(fs.readFileSync(path.join(__dirname, 'fixtures', 'identity-runtime.js'), 'utf8') + TAINT_RUNTIME + DYN_HELPER, ctx);
  vm.runInContext(code, ctx);
  await vm.runInContext('p1', ctx);
  assert.deepEqual(JSON.parse(vm.runInContext('JSON.stringify([calls, names])', ctx)), [[
    { spec: 'https://example.test/dir/a.js', opts: 'none', n: 3 },
    { spec: 'https://example.test/b.json', opts: { with: { type: 'json' } }, n: 3 },
    // The specifier came through a tainted read: the helper got the wrapper.
    { spec: 'https://example.test/c.js', opts: 'none', n: 3 },
    { spec: 'https://cdn.test/d.js', opts: 'none', n: 3 },
    { spec: 'bare', opts: 'none', n: 3 },
  ], ['https://example.test/dir/a.js']]);
  assert.equal(vm.runInContext('Object.getPrototypeOf(p3) === Promise.prototype', ctx), true);
});

test('dynamicImport: module calls reach the helper with import.meta.resolve; failures reject', () => {
  const path = require('node:path');
  // vm.SourceTextModule needs --experimental-vm-modules: run in a child process.
  const script = `
    const vm = require('node:vm');
    const fs = require('node:fs');
    const path = require('node:path');
    const { transform } = require(${JSON.stringify(require.resolve('..'))});
    const src = \`
      var log = [], o = {}, x = { y: './c' };
      var bad = { toString() { log.push('toString'); throw new Error('boom'); } };
      export const p = [import('./a.js'), import('../b.js', o), import(x.y)];
      export const q = import('unknown-bare', (log.push('opts'), undefined));
      q.catch((e) => log.push('caught ' + e.name));
      export const r = import(bad, (log.push('opts2'), undefined));
      r.catch((e) => log.push('caught ' + e.message));
      log.push('rest');
      export { log };\`;
    const { code } = transform(src, { sourceType: 'module', filename: 'm.js', runtimeName: '__rt', sourceMap: false,
      dynamicImport: { helper: '__dyn', scriptUrl: 'https://example.test/not-used.js' } });
    if (code.includes('not-used')) throw new Error('scriptUrl in a module: ' + code);
    const ctx = vm.createContext({ URL });
    vm.runInContext(fs.readFileSync(${JSON.stringify(path.join(__dirname, 'fixtures', 'identity-runtime.js'))}, 'utf8') +
      ${JSON.stringify(TAINT_RUNTIME + DYN_HELPER)}, ctx);
    const m = new vm.SourceTextModule(code, { context: ctx, identifier: 'https://example.test/dir/m.js',
      initializeImportMeta(meta) {
        // As a host resolver: relative and absolute URLs only; a bare specifier throws.
        meta.resolve = (s) => {
          if (!/^(\\.{1,2})?\\//.test(s) && !/^[a-z]+:/.test(s)) throw new TypeError('cannot resolve ' + s);
          return new URL(s, 'https://example.test/dir/m.js').href;
        };
      } });
    (async () => {
      await m.link(() => { throw new Error('no static imports'); });
      await m.evaluate();
      await Promise.allSettled([m.namespace.q, m.namespace.r]);
      process.stdout.write(JSON.stringify([JSON.parse(vm.runInContext('JSON.stringify(calls)', ctx)), m.namespace.p.length]) + '\\n');
      process.stdout.write(JSON.stringify(m.namespace.log));
    })().catch((e) => { console.error(e); process.exit(1); });`;
  const r = require('node:child_process').spawnSync(process.execPath, ['--experimental-vm-modules', '--no-warnings', '-e', script], { encoding: 'utf8' });
  assert.equal(r.status, 0, r.stderr);
  const [calls, log] = r.stdout.split('\n').map((l) => JSON.parse(l));
  assert.deepEqual(calls, [[
    { spec: 'https://example.test/dir/a.js', opts: 'none', n: 3 },
    { spec: 'https://example.test/b.js', opts: {}, n: 3 },
    { spec: 'https://example.test/dir/c', opts: 'none', n: 3 },
  ], 3]);
  // Options are evaluated before the specifier is converted; failures reject (the module
  // goes on) instead of throwing synchronously.
  assert.deepEqual(log, ['opts', 'opts2', 'toString', 'rest', 'caught TypeError', 'caught boom']);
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

test('directEval', () => {
  const o = { ...opts, runtimeName: '__rt', sourceMap: false, directEval: true };
  assert.equal(transform('eval(a, b); eval(); function f(eval) { eval(x) } (0, eval)(y);', o).code,
    '/* taintflow:transformed */eval(__rt.prepareEval(a,b));eval();function f(eval){__rt.intercept({type:"CallExpression",callee:()=>new __rt.Identifier(()=>eval),arguments:()=>[new __rt.Identifier(()=>x)]}).value;}__rt.intercept({type:"CallExpression",callee:()=>new __rt.RValue((0,eval)),arguments:()=>[new __rt.Identifier(()=>y)]}).value;');
  // false, undefined and null are the default.
  const v1 = transform('eval(s);', opts).code;
  assert.ok(!v1.includes('prepareEval'), v1);
  for (const v of [false, undefined, null]) assert.equal(transform('eval(s);', { ...opts, directEval: v }).code, v1);
  for (const [v, got] of [[1, 'a number'], ['true', '"true"'], [[], 'an array']]) {
    assert.throws(() => transform('eval(s)', { ...opts, directEval: v }), (e) => {
      assert.equal(e.code, 'Transform');
      assert.equal(e.message, `options.directEval must be a boolean, got ${got}`);
      return true;
    });
  }
});

// The output, run with the stub runtime (`prepareEval` returns the code), gives what the
// original gives: a direct eval sees the caller's scope (and its strictness), an indirect
// one the global scope.
test('directEval: the output evaluates like the original', () => {
  const vm = require('node:vm');
  const { createRuntime } = require('./stub-runtime.js');
  const o = { ...opts, runtimeName: '__rt', sourceMap: false, directEval: true };
  // Each case leaves its result in `r`; `a` is also a global.
  const cases = [
    // The behaviour vector of the option.
    'function g() { var a = 1; return eval("a") } r = g();',
    'function g() { var z = 1; return eval("z") } r = g();',
    'r = (function () { var a = 2; return (eval)("a") })();',
    'r = (function () { var a = 2; return ((eval))("a") })();',
    // Indirect and ordinary calls see the global scope or are other functions.
    'r = (function () { var a = 2; return (0, eval)("a") })();',
    'r = (function () { var a = 2; return eval?.("a") })();',
    'r = (function () { var a = 2; var e = eval; return e("a") })();',
    'r = (function () { var a = 2; return globalThis.eval("a") })();',
    'r = (function (eval) { var a = 2; return eval("a") })((s) => s + "!");',
    'r = (function () { var a = 2; return [eval][0]("a") })();',
    // Closures, arguments, this.
    'r = (function () { var a = 3; return function () { return eval("a + 1") }; })()();',
    'r = (function () { return eval("arguments.length") })(1, 2, 3);',
    'r = ({ k: 4, m: function () { return eval("this.k") } }).m();',
    'r = (function () { var a = 5; return (() => eval("a"))(); })();',
    'r = (function () { var a = 6; eval("a = 7"); return a; })();',
    'r = (function () { eval("var b = 8"); return typeof b; })();',
    'r = (function () { eval("function h() { return 9 }"); return h(); })();',
    'r = (function () { var a = 10; return eval("eval(\'a\')"); })();',
    // Strict code: eval code is strict, its vars stay inside.
    'r = (function () { "use strict"; eval("var b = 8"); return typeof b; })();',
    'r = (function () { "use strict"; return eval("(function () { return typeof this })()"); })();',
    'r = (function () { return eval("(function () { return typeof this })()"); })();',
    'r = (function () { "use strict"; var a = 11; return eval("a"); })();',
    'class C { m() { var a = 12; eval("var b = 1"); return [eval("a"), typeof b]; } } r = new C().m();',
    // Arguments other than a string, none, more than one (evaluated, in order).
    'r = eval(42);',
    'r = eval({ k: 13 }).k;',
    'r = eval();',
    'var log = []; r = [eval("a", log.push(1), log.push(2)), log];',
    'r = (function () { var a = 14; return eval("a", a = 15); })();',
    // Generators, async functions, arrows, default parameters (lowered to ES5).
    'function* g() { var a = 16; yield eval("a"); } r = g().next().value;',
    'r = ((x = 17) => eval("x"))();',
    'r = (function () { var a = 18; return eval(`a`); })();',
    'r = (function () { for (var a of [19]) return eval("a"); })();',
    // User names next to bindings that lowering adds keep their names.
    'var o = { m() { var _this = 20; var g = () => this; return eval("_this") } }; r = o.m();',
    'r = (function () { var _loop = 21; var fs = []; for (let i = 0; i < 1; i++) fs.push(() => i); return eval("_loop") })();',
    'r = (function () { var _class_call_check = 22; class A {} new A(); return eval("_class_call_check") })();',
    'r = (function () { var g = () => 1; class A {} return eval("g.name + A.name") })();',
  ];
  const run = (code) => {
    const ctx = vm.createContext({ __rt: createRuntime() });
    vm.runInContext('var a = "global", r;', ctx);
    vm.runInContext(code, ctx);
    return JSON.stringify(vm.runInContext('r', ctx));
  };
  for (const src of cases) {
    const want = run(src);
    assert.equal(run(transform(src, o).code), want, src);
  }
  // The point of the option: without it the interception makes the eval indirect.
  const g = 'function g() { var a = 1; return eval("a") } r = g();';
  assert.equal(run(g), '1');
  assert.equal(run(transform(g, { ...o, directEval: false }).code), '"global"');
});

// Strict calling code calls `prepareEvalStrict`; with `strictContext` all code is strict and
// runs like the original in a strict context.
test('directEval: prepareEvalStrict in strict code, strictContext', () => {
  const vm = require('node:vm');
  const { createRuntime } = require('./stub-runtime.js');
  const kinds = (src, options) => {
    const rt = createRuntime();
    const calls = [];
    rt.prepareEval = (c) => (calls.push('sloppy'), c);
    rt.prepareEvalStrict = (c) => (calls.push('strict'), c);
    vm.runInNewContext(transform(src, { ...opts, runtimeName: '__rt', sourceMap: false, directEval: true, ...options }).code, { __rt: rt });
    return calls.join(',');
  };
  assert.equal(kinds('eval("1"); (function () { "use strict"; eval("2") })();'), 'sloppy,strict');
  assert.equal(kinds('class A { m() { return eval("1") } static k = eval("2") } new A().m(); eval("3");'), 'strict,strict,sloppy');
  assert.equal(kinds('eval("1");', { sourceType: 'module' }), 'strict');
  assert.equal(kinds('eval("1"); (function () { eval("2") })();', { strictContext: true }), 'strict,strict');
  // The code of the eval runs as strict code when the original does.
  const cases = [
    'r = (function () { eval("var b = 1"); return typeof b; })();',
    'r = (function () { return eval("(function () { return typeof this })()"); })();',
    'r = (function () { var a = 2; return eval("a"); })();',
  ];
  const run = (code, wrap) => {
    const ctx = vm.createContext({ __rt: createRuntime() });
    vm.runInContext('var r;', ctx);
    vm.runInContext(wrap ? `(function () { "use strict";\n${code}\n})();` : code, ctx);
    return JSON.stringify(vm.runInContext('r', ctx));
  };
  for (const src of cases) {
    const out = transform(src, { ...opts, runtimeName: '__rt', sourceMap: false, directEval: true, strictContext: true }).code;
    assert.ok(!out.includes('use strict'), out);
    assert.equal(run(out, true), run(src, true), src);
  }
  assert.throws(() => transform('eval(s)', { ...opts, strictContext: 'yes' }), /options.strictContext must be a boolean/);
});

// With strictContext the source is strict code: what Node refuses in a strict function
// body is a Parse error, what it accepts is transformed.
test('strictContext: sloppy-only syntax is a parse error', () => {
  const strictNode = (src) => { try { new Function(`"use strict";\n${src}`); return true; } catch { return false; } };
  for (const src of ['with (o) x;', 'var a = 010;', "var s = '\\01';", "var s = '\\8';", 'var a = 08;', 'delete x;',
    'function f(a, a) {}', 'var let = 1;', 'var static = 1;', 'var implements = 1;', 'eval = 1;', 'arguments++;',
    '[eval] = a;', '({eval} = o);', 'function f(eval) {}', 'if (x) function f() {}', 'var s = "\\0"; delete o.x;',
    'var o = {eval, let: 1}; o.static = 2;']) {
    const ok = strictNode(src);
    for (const extra of [{}, { runtimeName: '__rt', strictDescriptions: true, directEval: true, assignLocation: true }]) {
      if (ok) {
        transform(src, { ...opts, ...extra, strictContext: true });
      } else {
        assert.throws(() => transform(src, { ...opts, ...extra, strictContext: true }), (e) => e.code === 'Parse', src);
      }
    }
    transform(src, opts);
  }
});

// assignLocation: the output, run with a stub runtime whose `assignLocation` records the
// value, assigns it to the vm's global `location` and returns it, ends with the same
// `location` and results as the original; the runtime sees each assignment to the global.
test('assignLocation: vm differential with a recording runtime', () => {
  const vm = require('node:vm');
  const { createRuntime } = require('./stub-runtime.js');
  const run = (code, withRuntime) => {
    const calls = [];
    const ctx = vm.createContext({ location: 'start' });
    if (withRuntime) {
      const rt = createRuntime();
      rt.assignLocation = (v) => (calls.push(v), ctx.location = rt.Flow.of(v).release(), v);
      ctx.__rt = rt;
    }
    vm.runInContext('var r;', ctx);
    vm.runInContext(code, ctx);
    return { out: JSON.stringify([vm.runInContext('r', ctx), ctx.location]), calls };
  };
  const cases = [
    ["location = 'a'; r = location;", ['a']],
    ["location += '#x'; r = location;", ['start#x']],
    ["var a; r = (a = location = 'q') + a;", ['q']],
    ["r = [location = 'x', location, (location = 'y', 1)];", ['x', 'y']],
    ["(location) = 'p'; r = 1;", ['p']],
    ["function g(location) { location = 1; return location } r = [g(5), location];", []],
    ["function h() { var location; location = 2; return location } r = [h(), location];", []],
    ["{ let location = 0; location = 3; r = location }", []],
    ["var f = () => { location = 'z' }; f(); r = location;", ['z']],
    ["[location] = ['d']; r = location;", ['d']],
    ["({ location } = { location: 'e' }); r = location;", ['e']],
    ["for (location of ['f', 'g']); r = location;", ['f', 'g']],
    ["location ||= 'h'; location &&= 'i'; r = location;", ['i']],
    ["location = 3; location **= 2; r = location;", [3, 9]],
    ["class A { m() { location = 'm'; return location } } r = new A().m();", ['m']],
    ["(function () { 'use strict'; location = 's' })(); r = location;", ['s']],
    ["r = location = location.toUpperCase();", ['START']],
    ["var o = { location: 1 }; o.location = 2; r = o.location;", []],
    ["location++; r = location;", []],
    // A classic script's top-level `var location` is the global (no new binding).
    ["var location = 'a'; r = location;", ['a']],
    ["var a = 1, location = 'b', c = location; r = c;", ['b']],
    ["var location; location = 'c'; r = location;", ['c']],
    ["if (true) var location = 'i'; r = location;", ['i']],
    ["for (var location = 'f'; false;); r = location;", ['f']],
    ["var location; function k() { location = 'k' } k(); r = location;", ['k']],
    ["function m() { var location = 'x'; location = 'y'; return location } r = [m(), location];", []],
  ];
  // The vm runs the code as a classic script of the context.
  const profile = { runtimeName: '__rt', strictDescriptions: true, directEval: true, assignLocation: true, classicScript: true };
  for (const [src, calls] of cases) {
    const want = run(src, false);
    for (const lowering of [undefined, 'none']) {
      if (lowering === 'none' && /class|\*\*=|\|\|=/.test(src)) continue;
      // ES5 block scoping turns a top-level block's `let location` into `var location`,
      // a declaration of the global (with or without the option): only unlowered.
      if (lowering === undefined && /let location/.test(src)) continue;
      const opts2 = { ...opts, ...profile, sourceMap: false, ...(lowering ? { _lowering: lowering } : {}) };
      const out = transform(src, opts2).code;
      const got = run(out, true);
      assert.equal(got.out, want.out, `${src}\n${out}`);
      if (lowering === undefined) assert.deepEqual(got.calls, calls, `${src}\n${out}`);
    }
  }
  // In a module a top-level `var location` is a binding of the module.
  const mod = transform("var location = 'm'; location = 'n'; export {};", { ...profile, sourceType: 'module', filename: 'u.js', sourceMap: false }).code;
  assert.ok(!mod.includes('assignLocation'), mod);
  assert.ok(transform("var location = 'm';", { ...opts, ...profile }).code.endsWith("__rt.assignLocation('m');".replace(/'/g, '"')));
  // Without classicScript (eval code, function bodies, modules parsed as scripts) a
  // top-level `var location` is a binding: a strict eval program has its own variables.
  for (const src of ["var location = 'm'; location = 'n';", "'use strict'; var location; location = 'n';"]) {
    const out = transform(src, { ...opts, ...profile, classicScript: false, sourceMap: false }).code;
    assert.ok(!out.includes('assignLocation'), out);
    const vm = require('node:vm');
    const ctx = vm.createContext({ location: 'start', __rt: require('./stub-runtime.js').createRuntime() });
    vm.runInContext(`(0, eval)(${JSON.stringify(out)})`, ctx);
    assert.equal(ctx.location, src.includes('use strict') ? 'start' : 'n', src);
  }
  assert.throws(() => transform('var location = u', { ...opts, classicScript: 1 }), /options.classicScript must be a boolean/);
  // Off by default, type check.
  assert.ok(!transform('location = u', opts).code.includes('assignLocation'));
  assert.equal(transform('location = u', { ...opts, assignLocation: true }).code, '/* taintflow:transformed */taintflow.assignLocation(u);');
  assert.throws(() => transform('location = u', { ...opts, assignLocation: 1 }), /options.assignLocation must be a boolean/);
});

// forIn: the output, run with the stub runtime (no wrappers), behaves like the original:
// enumeration order, inherited and shadowed keys, deletion and addition during the loop,
// labels, closures over `let` keys, every kind of head, Annex B initializers, generators
// and async functions. As a sloppy script, as a strict one where the source allows it.
const FOR_IN_CASES = [
  "var o = {b: 1, a: 2, 2: 0, 1: 0}; r = []; for (var k in o) r.push(k);",
  "function P() { this.own = 1 } P.prototype.inh = 2; var o = new P(); Object.defineProperty(o, 'hid', {value: 1, enumerable: false}); r = []; for (var k in o) r.push(k);",
  "var p = {x: 1, y: 2}; var o = Object.create(p); Object.defineProperty(o, 'x', {value: 0, enumerable: false}); r = []; for (var k in o) r.push(k);",
  "var o = {a: 1, b: 2, c: 3}; r = []; for (var k in o) { r.push(k); delete o.b; }",
  "var o = {a: 1}; r = []; for (var k in o) { r.push(k); o.z = 1; }",
  "r = []; outer: for (var i in {a: 1, b: 1}) { inner: for (var j in {x: 1, y: 1}) { if (j === 'y') continue outer; if (i === 'b') break outer; r.push(i + j); } }",
  "r = []; a: b: for (const k in {p: 1, q: 1, s: 1}) { if (k === 'p') continue a; if (k === 's') break b; r.push(k); }",
  "var fs = []; for (let k in {a: 1, b: 1}) fs.push(function () { return k }); r = fs.map(function (f) { return f() });",
  "var fs = []; for (const k in {a: 1, b: 1}) fs.push(() => k); r = fs.map((f) => f());",
  "r = []; for (let k in {a: 1}) { let k = 'z'; r.push(k); }",
  "var t = {}; r = []; for (t.x in {a: 1, b: 1}) r.push(t.x);",
  "var n = 0, t = {}; function g() { n++; return t } for (g()['x' + n] in {a: 1, b: 1, c: 1}); r = [n, t];",
  "var o = {m: function () { var out = []; for (this.k in {a: 1, b: 1}) out.push(this.k); return out }}; r = o.m();",
  "var k; r = []; for (k in {a: 1, b: 1}) r.push(k); r.push(k);",
  "r = []; for (var [a, b] in {xy: 1, pq: 1}) r.push(b + a);",
  "r = []; var a, b; for ([a, b] in {xy: 1, pq: 1}) r.push(b + a);",
  "r = []; for (var {length: n} in {abc: 1, de: 1}) r.push(n);",
  "var t = {}; r = []; for ([t.p, t.q] in {mn: 1}) r.push(t.p + t.q);",
  "r = 0; for (var k in null) r++; for (var k in undefined) r++;",
  "r = []; for (var k in 'ab') r.push(k);",
  "r = []; var a = [5, 6]; a.x = 1; for (var k in a) r.push(k);",
  "for (var k in {a: 1}) for (var k in {b: 1}); r = k;",
  "var log = []; var p = new Proxy({a: 1, b: 2}, {ownKeys(t) { log.push('ownKeys'); return Reflect.ownKeys(t) }}); r = []; for (var k in p) r.push(k); r.push(log.length);",
  "var n = 0; r = []; for (var k in (n++, {a: 1, b: 1})) r.push(k + n);",
  "r = []; lbl: for (var k in {a: 1, b: 1}) { switch (k) { case 'a': continue lbl; } r.push(k); }",
  "function* g(o) { for (var k in o) { yield k; delete o.c; } } r = []; for (var v of g({a: 1, b: 1, c: 1})) r.push(v);",
  "function* g(o) { l: for (const k in o) { if (k === 'b') continue l; yield k; } } r = [...g({a: 1, b: 1, c: 1})];",
  "function* g() { var t = {}; for (t.k in yield 0) yield t.k; } var it = g(); it.next(); r = [it.next({x: 1, y: 1}).value, it.next().value, it.next().done];",
  "async function h(o) { var out = []; for (const k in o) { out.push(await k); delete o.b; } return out } h({a: 1, b: 2, c: 3}).then(function (v) { r = v });",
  "async function h(o) { var out = []; for (let k in await o) out.push(k); return out } h(Promise.resolve({a: 1, b: 2})).then(function (v) { r = v });",
];
// Annex B initializers are sloppy-only.
const FOR_IN_SLOPPY = [
  "for (var k = 'init' in null); r = k;",
  "var n = []; for (var k = (n.push('init'), 'i') in (n.push('obj'), {a: 1})) n.push(k); r = [n, k];",
];

async function runForIn(code, { strict, withRuntime, extra }) {
  const vm = require('node:vm');
  const { createRuntime } = require('./stub-runtime.js');
  const ctx = vm.createContext({});
  if (withRuntime) ctx.__rt = Object.assign(createRuntime(), extra ? extra(ctx) : {});
  vm.runInContext('var r;', ctx);
  vm.runInContext(strict ? `'use strict';${code}` : code, ctx);
  for (let i = 0; i < 5; i++) await new Promise(setImmediate);
  return JSON.stringify(vm.runInContext('r', ctx));
}

const FOR_IN_PROFILE = { runtimeName: '__rt', strictDescriptions: true, directEval: true, assignLocation: true, forIn: true };

test('forIn: vm differential with the stub runtime', async () => {
  for (const [src, strictToo] of [...FOR_IN_CASES.map((s) => [s, true]), ...FOR_IN_SLOPPY.map((s) => [s, false])]) {
    for (const strict of strictToo ? [false, true] : [false]) {
      const want = await runForIn(src, { strict });
      assert.notEqual(want, undefined, src);
      for (const lowering of [undefined, 'none']) {
        const code = (strict ? "'use strict';" : '') + src;
        const o = { ...opts, ...FOR_IN_PROFILE, sourceMap: false, ...(lowering ? { _lowering: lowering } : {}) };
        const run = async (forIn) => {
          const out = transform(code, { ...o, forIn }).code;
          const r = await runForIn(out.replace(/^\/\* taintflow:transformed \*\/("use strict";)?/, ''), { strict, withRuntime: true })
            .catch((e) => e.name);
          return [out, r];
        };
        const [out, got] = await run(true);
        assert.ok(out.includes('__rt.forInObject('), `${src}\n${out}`);
        // A head the ES5 lowering itself gets wrong (an undeclared temporary for a member
        // or pattern head, a ReferenceError in strict code) fails without the option too.
        const [, without] = await run(false);
        if (without !== want) {
          assert.ok(!lowering && strict && /for \((\w+\.|\[|g\(\)|this\.)/.test(src), `${src}: ${without}`);
          continue;
        }
        assert.equal(got, want, `${strict ? 'strict ' : ''}${lowering || 'es5'}: ${src}\n${out}`);
      }
    }
  }
  // A `let`/`const` head is in its temporal dead zone in RIGHT (unlowered; ES5 lowering
  // turns the head into a `var` before the taint pass).
  for (const src of ["{ let k = {a: 1}; for (let k in k); }", "{ const [a] = ['x']; for (const [a] in {a}); }"]) {
    assert.throws(() => require('node:vm').runInNewContext(src), /ReferenceError|before initialization/, src);
    const out = transform(src, { ...opts, ...FOR_IN_PROFILE, sourceMap: false, _lowering: 'none' }).code;
    const vm = require('node:vm');
    const ctx = vm.createContext({ __rt: require('./stub-runtime.js').createRuntime() });
    assert.throws(() => vm.runInContext(out, ctx), (e) => e.name === 'ReferenceError', out);
  }
  // As a module (strict, top-level await).
  const out = transform("var r = []; for (const k in await Promise.resolve({a: 1, b: 2})) r.push(k); globalThis.r = r;",
    { ...FOR_IN_PROFILE, sourceType: 'module', filename: 'u.js', sourceMap: false, _lowering: 'none' }).code;
  assert.match(out, /\{const _tfForInObject=await /);
});

// With a runtime whose wrappers stand for an object: the loop enumerates the wrapped
// object, in its order and with its deletions, and every key it yields is reported as
// tainted by `forInKey`. The original enumerates the wrapper's own fields.
test('forIn: keys come from the wrapped object and are tainted', async () => {
  class Wrapper { constructor(target) { this.target = target; this.taint = 'T'; } }
  let tainted;
  const extra = (ctx) => {
    tainted = [];
    ctx.wrap = (t) => new Wrapper(t);
    const base = require('./stub-runtime.js').createRuntime();
    return {
      forInObject: (v) => (v instanceof Wrapper ? v.target : v),
      forInKey: (o, k) => (o instanceof Wrapper ? (tainted.push(k), k) : k),
      // Operations on a wrapper act on what it stands for (the `in` check of a lowered
      // generator's key loop).
      intercept: (d) => (d.type === 'BinaryExpression' && d.operator === 'in'
        ? new base.RValue(((a, b) => a in (b instanceof Wrapper ? b.target : b))(d.left().value, d.right().value))
        : base.intercept(d)),
    };
  };
  // [source, the keys forInKey must see (ES5 lowering, no lowering)]
  const cases = [
    ["var t = {b: 1, a: 2, 1: 0}; r = []; for (var k in w) r.push(k);", ['1', 'b', 'a']],
    ["var t = {a: 1, b: 2, c: 3}; r = []; for (var k in w) { r.push(k); delete t.b; }", ['a', 'c']],
    ["var t = {a: 1, b: 2}; var h = {}; r = []; l: for (h.k in w) { if (h.k === 'a') continue l; r.push(h.k); }", ['a', 'b']],
    ["var t = {xy: 1}; r = []; for (let [a, b] in w) r.push(b, a);", ['xy']],
    // Lowered, the generator collects the keys first and skips the deleted ones later.
    ["var t = {a: 1, b: 2, c: 3}; function* g(o) { for (var k in o) { yield k; delete t.b; } } r = [...g(w)];",
      ['a', 'b', 'c'], ['a', 'c']],
  ];
  for (const [src, keysEs5, keysNone = keysEs5] of cases) {
    const want = await runForIn(src.replace(/\bw\b/g, 't'), { strict: false });
    const plain = await runForIn(src.replace(/(var t = [^;]*;)/, '$1 var w = {target: t, taint: "T"};'), { strict: false });
    assert.notEqual(plain, want, src);
    for (const lowering of [undefined, 'none']) {
      const out = transform(src.replace(/(var t = [^;]*;)/, '$1 var w = wrap(t);'),
        { ...opts, ...FOR_IN_PROFILE, sourceMap: false, ...(lowering ? { _lowering: lowering } : {}) }).code;
      const got = await runForIn(out, { strict: false, withRuntime: true, extra });
      assert.equal(got, want, `${lowering || 'es5'}: ${src}\n${out}`);
      assert.deepEqual(tainted, lowering ? keysNone : keysEs5, `${lowering || 'es5'}: ${src}`);
    }
  }
});

test('forIn: off by default, type check, continue to a label stays valid', () => {
  const src = 'lbl: for (const k in o) { continue lbl }';
  assert.ok(!transform(src, opts).code.includes('forIn'));
  assert.equal(transform(src, { ...opts, forIn: false }).code, transform(src, opts).code);
  for (const lowering of [undefined, 'none']) {
    const out = transform(src, { ...opts, forIn: true, ...(lowering ? { _lowering: lowering } : {}) }).code;
    assert.ok(out.includes('lbl:for(const _tfForInKey in taintflow.forInObject(_tfForInObject))'), out);
    new Function(out);
    new Function(`'use strict';${out}`);
  }
  assert.throws(() => transform(src, { ...opts, forIn: 'yes' }), /options.forIn must be a boolean/);
});

// The runtime sees every argument of a direct eval, once, and only direct evals.
test('directEval: prepareEval gets all arguments', () => {
  const vm = require('node:vm');
  const { createRuntime } = require('./stub-runtime.js');
  const rt = createRuntime();
  const calls = [];
  rt.prepareEval = (...args) => (calls.push(args), args[0]);
  const src = 'var n = 0; eval("1", ++n, "x"); eval(); (0, eval)("2"); eval?.("3"); eval(eval("4"));';
  vm.runInNewContext(transform(src, { ...opts, runtimeName: '__rt', directEval: true }).code, { __rt: rt });
  assert.deepEqual(calls, [['1', 1, 'x'], ['4'], [4]]);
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
      kept_worker: '('.repeat(2400) + '1' + ')'.repeat(2400),
      just_over: 'x=' + 'a+'.repeat(10000) + '1;',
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
  for (const k of ['chain_1mb', 'parens', 'brackets', 'functions', 'ternaries', 'members', 'just_over']) {
    assert.equal(out[k], 'Transform: input nesting too deep', k);
  }
  // 2400 parentheses (4 levels each; small input: the kept worker) are within
  // the limit of 10 000 levels.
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

// Runs `code` (a script or a module) in a child process with the identity
// runtime and returns what it prints.
function runIdentity(code, sourceType) {
  const cp = require('node:child_process');
  const fs = require('node:fs');
  const os = require('node:os');
  const path = require('node:path');
  const runtime = path.join(__dirname, 'fixtures', 'identity-runtime.js');
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'tf-identity-'));
  try {
    const file = path.join(dir, sourceType === 'module' ? 'u.mjs' : 'u.js');
    fs.writeFileSync(file, code);
    const load = sourceType === 'module'
      ? `import(${JSON.stringify(require('node:url').pathToFileURL(file).href)}).catch((e) => console.log('THROW', e.message));`
      : `require(${JSON.stringify(file)});`;
    // Also as `__rt`, for output made with `runtimeName: '__rt'`.
    const r = cp.spawnSync(process.execPath, ['-e', `require(${JSON.stringify(runtime)}); globalThis.__rt = taintflow; ${load}`], { encoding: 'utf8' });
    assert.equal(r.status, 0, r.stderr);
    return r.stdout;
  } finally {
    fs.rmSync(dir, { recursive: true, force: true });
  }
}

// `(o?.m)()` calls `o.m` with `this` = `o`, as `o.m()` does; the lowered
// callee must keep it (Babel binds it the same way).
test('optional member in parentheses as callee keeps this', () => {
  const body = `
    var o = { m: function (x) { return this === o && x; }, p: { m: function () { return this === o.p; } } };
    var a = { b: { c: function () { return this === a.b; } } };
    var n = null, k = "m", log = [];
    log.push((o?.m)(1), ((o?.m))(2), (o?.[k])(3), (o.p?.m)(), (a?.b.c)(), (a?.b?.c)(), (o?.p.m)());
    log.push((o?.m)?.(4), (a?.b)?.c());
    o.t = function () { return this === o; }; log.push((o?.t)\`x\`);
    try { (n?.m)(log.push("arg")); } catch (e) { log.push(e.constructor.name); }
    log.push(typeof (n?.m), (o?.m).call(o, 5));`;
  const cases = [
    ['script', body + '\nconsole.log(log.join());'],
    ['module', body + '\nlog.push((o?.m)(await 6), (o?.m)?.(await 7));\nconsole.log(log.join());'],
  ];
  for (const [sourceType, src] of cases) {
    const original = runIdentity(src, sourceType);
    assert.ok(original.startsWith('1,2,3,true,true,true,true,4,true,true,arg,TypeError,undefined,5'), original);
    const out = transform(src, { sourceType, filename: 'u.js', sourceMap: false });
    assert.ok(!out.code.includes('?.'), out.code);
    assert.equal(runIdentity(out.code, sourceType), original, sourceType);
  }
});

// `delete (o?.p.v)` deletes `o.p.v`, like `delete o?.p.v` (the parentheses
// keep the reference).
test('delete of an optional chain in parentheses', () => {
  const src = `
    var o = { p: { v: 1, w: 2 }, q: 3 }, n = null, k = "q";
    console.log([delete (o?.p.v), "v" in o.p, delete ((o?.p.w)), "w" in o.p, delete (o?.[k]), k in o,
      delete (n?.x), delete (n?.x.y)].join());`;
  for (const sourceType of ['script', 'module']) {
    const original = runIdentity(src, sourceType);
    assert.equal(original, 'true,false,true,false,true,false,true,true\n', sourceType);
    const out = transform(src, { sourceType, filename: 'u.js', sourceMap: false });
    assert.ok(!out.code.includes('?.'), out.code);
    assert.equal(runIdentity(out.code, sourceType), original, sourceType);
  }
});

// Lowered class methods become named function expressions; a method named
// like an outer binding it uses (`k() { return k; }`) must still see the
// outer binding, not its own function (a known pitfall of class lowering).
test('class method named like an outer binding it references', () => {
  const src = `
    var k = 1, get = 2, set = 3, log = [];
    class A { k() { return k; } static s() { return k; } }
    log.push(new A().k() === 1, A.s() === 1);
    var B = class { k() { return k; } };
    var C = class C2 { k() { return k; } static k() { return k; } };
    log.push(new B().k() === 1, new C().k() === 1, C.k() === 1);
    class D { static k() { return k; } get k() { return k; } set k(v) { log.push(v + k === 2); } }
    log.push(D.k() === 1, new D().k === 1); new D().k = 1;
    class E { get g() { return get; } set s(v) { log.push(set === 3); } }
    log.push(new E().g === 2); new E().s = 0;
    class F { [k]() { return k; } ["k"]() { return k; } static [get]() { return get; } }
    log.push(new F()[1]() === 1, new F().k() === 1, F[2]() === 2);
    function outer(p) { class H { p() { return p; } } return new H().p() === 4; }
    log.push(outer(4));
    class I extends A { k() { return k + super.k(); } }
    log.push(new I().k() === 2);
    let m = 5; class G { m() { return m; } *g() { yield m; } }
    log.push(new G().m() === 5, new G().g().next().value === 5);
    var N = 6; var Q = class N { N() { return N; } }; log.push(new Q().N() === Q, N === 6);
    console.log(log.join());`;
  for (const sourceType of ['script', 'module']) {
    const original = runIdentity(src, sourceType);
    assert.equal(original, Array(19).fill('true').join() + '\n', sourceType);
    const out = transform(src, { sourceType, filename: 'u.js', sourceMap: false });
    assert.ok(out.code.includes('_create_class'), out.code);
    assert.equal(runIdentity(out.code, sourceType), original, sourceType);
  }
});

// Runs `code` in a fresh vm context (a sloppy or strict script, or a module)
// with the identity runtime. Returns what it prints and the global properties
// it added, each with whether it already existed when the code started to run
// (a top-level declaration of a script does, an assignment to an undeclared
// name does not).
function runVm(code, kind) {
  const cp = require('node:child_process');
  const path = require('node:path');
  const runtime = path.join(__dirname, 'fixtures', 'identity-runtime.js');
  const driver = `
    const vm = require('node:vm'), fs = require('node:fs');
    const out = [];
    let declared = null;
    const ctx = vm.createContext({ print: (s) => out.push(String(s)), snap: () => { declared = new Set(Object.getOwnPropertyNames(g())); } });
    const g = () => vm.runInContext('globalThis', ctx);
    // In strict code the runtime's member assignments are strict too (a
    // non-writable property throws).
    vm.runInContext(${JSON.stringify(kind === 'sloppy' ? '' : '"use strict";')} + fs.readFileSync(${JSON.stringify(runtime)}, 'utf8'), ctx);
    const before = new Set(Object.getOwnPropertyNames(g()));
    // \`snap()\` right after the directive prologue.
    const code = fs.readFileSync(0, 'utf8').replace(/^(\\/\\*[^*]*\\*\\/)?("use strict";)?/, (m) => m + 'snap();');
    const done = () => {
      const added = Object.getOwnPropertyNames(g()).filter((n) => !before.has(n))
        .map((n) => [n, !!declared && declared.has(n)]);
      process.stdout.write(JSON.stringify({ out, added }));
    };
    (async () => {
      try {
        if (${JSON.stringify(kind)} === 'module') {
          const m = new vm.SourceTextModule(code, { context: ctx });
          await m.link(() => { throw new Error('no imports'); });
          await m.evaluate();
        } else {
          vm.runInContext(code, ctx);
        }
        await new Promise((r) => setTimeout(r, 20));
      } catch (e) { out.push('THROW ' + e.constructor.name); }
      done();
    })();`;
  const r = cp.spawnSync(process.execPath, ['--experimental-vm-modules', '--no-warnings', '-e', driver], { input: code, encoding: 'utf8' });
  assert.equal(r.status, 0, r.stderr);
  return JSON.parse(r.stdout);
}

// A for-in/for-of whose head is a member expression is ES5 already and must
// stay as it is: no temporary (an undeclared one would be an implicit global
// in a sloppy script and a ReferenceError in strict code, and would make a
// user binding of the same name get renamed). A destructuring head gets a
// declared temporary. Getters, setters and the member's object and key are
// evaluated once per iteration, as in the original.
test('for-in and for-of with a member or pattern head', () => {
  const members = `
    var log = [], n = 0;
    var o = { get x() { log.push('get'); return this._x; }, set x(v) { log.push('set:' + v); this._x = v; } };
    var obj = { a: 1, b: 2 }, arr = ['p', 'q'];
    function tgt() { log.push('tgt' + (++n)); return o; }
    function key() { log.push('key'); return 'x'; }
    for (o.x in obj) log.push('body:' + o._x);
    for (tgt().x in obj);
    for (tgt()[key()] in obj);
    for ((o.x) in obj);
    for (o.x of arr) log.push(o._x);
    for (tgt()[key()] of arr);
    l1: for (o.x in obj) { for (o.w in obj) { if (o.w === 'a') continue l1; log.push('inner'); } log.push('never'); }
    l2: for (o.x of arr) { if (o._x === 'q') break l2; log.push('l2:' + o._x); }
    function fi() { var r = []; for (this.x in obj) r.push(this.x); return r.join(); }
    function fo() { var r = []; for (this.x of arr) r.push(this.x); return r.join(); }
    log.push(fi.call({}), fo.call({}));
    function* g() { for (o.x in obj) yield o._x; for (o.x of arr) yield o._x; }
    var it = g(), s; while (!(s = it.next()).done) log.push('gen:' + s.value);
    async function h() { var r = []; for (o.x in obj) r.push(await o._x); for (tgt().x of arr) r.push(await o._x); return r.join(); }
    var ro = Object.defineProperty({}, 'x', { value: 0, writable: false });
    try { for (ro.x in obj) log.push('ro:' + ro.x); } catch (e) { log.push(e.constructor.name); }
    try { for (ro.x of arr) log.push('ro:' + ro.x); } catch (e) { log.push(e.constructor.name); }
    var ref = 'user', _ref = 'user2';
    function inner() { var ref = 'in'; for (o.x in obj); return ref; }
    log.push(ref, _ref, inner());
    print(log.join('|'));
    h().then((v) => print('async:' + v));`;
  const patterns = `
    var log = [], a = {}, c = {}, d = 'k', o = {}, obj = { ab: 1, cd: 2 };
    var p = { set v(x) { log.push('set:' + x); } };
    for ([a.b, c[d]] of [[1, 2], [3, 4]]) log.push(a.b + ',' + c.k);
    for ({ length: o.y } in obj) log.push(o.y);
    for ([o.z, p.v] in obj) log.push(o.z);
    function fp() { var ref = 'in', r = []; for ([this.m] in obj) r.push(this.m); for ({ 1: this.m } in obj) r.push(this.m); return r.join() + ref; }
    log.push(fp.call({}));
    function* g() { for ([a.b] in obj) yield a.b; for ({ 0: a.c } in obj) yield a.c; }
    var it = g(), s; while (!(s = it.next()).done) log.push('gen:' + s.value);
    l: for ([o.z] in obj) { for ({ 0: o.w } in obj) continue l; }
    log.push(o.z, o.w);
    var ref = 'user';
    log.push(ref);
    print(log.join('|'));`;
  for (const [name, body] of [['members', members], ['patterns', patterns]]) {
    for (const kind of ['sloppy', 'strict', 'module']) {
      const src = (kind === 'strict' ? '"use strict";' : '') + body;
      const sourceType = kind === 'module' ? 'module' : 'script';
      const original = runVm(src, kind);
      assert.equal(original.out.length, name === 'members' ? 2 : 1, `${name} ${kind}: ${original.out}`);
      assert.ok(!original.out.some((l) => l.startsWith('THROW')), `${name} ${kind}: ${original.out}`);
      const out = transform(src, { sourceType, filename: 'u.js', sourceMap: false });
      const lowered = runVm(out.code, kind);
      assert.deepEqual(lowered.out, original.out, `${name} ${kind}\n${out.code}`);
      const orig = new Set(original.added.map(([n]) => n));
      const extra = lowered.added.filter(([n]) => !orig.has(n));
      // Nothing assigned to an undeclared name (a module declares no globals).
      assert.deepEqual(extra.filter(([, decl]) => !decl || kind === 'module'), [], `${name} ${kind}`);
      // The user's `ref` keeps its name; no temporary named like it.
      if (kind !== 'module') assert.ok(lowered.added.some(([n]) => n === 'ref'), `${name} ${kind}`);
      const refs = extra.map(([n]) => n).filter((n) => /ref/i.test(n));
      if (name === 'members' || kind === 'module') assert.deepEqual(refs, [], `${name} ${kind}`);
    }
  }
});

// Runs a classic script in a fresh VM context with the identity runtime (as
// `taintflow` and `__rt`): what it logs (and awaits `done` if it sets it),
// and the context.
async function runScript(code) {
  const fs = require('node:fs');
  const path = require('node:path');
  const vm = require('node:vm');
  const log = [];
  const ctx = vm.createContext({ console: { log: (...a) => log.push(a.join(' ')) } });
  vm.runInContext(fs.readFileSync(path.join(__dirname, 'fixtures', 'identity-runtime.js'), 'utf8') +
    '\nglobalThis.__rt = taintflow;', ctx);
  try {
    vm.runInContext(code, ctx);
    if (ctx.done) await ctx.done;
  } catch (e) {
    log.push(`THROW ${e.constructor.name}: ${e.message}`);
  }
  return { log: log.join('\n'), ctx };
}

const keepBlockScoping = { runtimeName: '__rt', lowering: { exclude: ['block-scoping'] }, sourceMap: false };

test('lowering.exclude block-scoping: behaviour vectors', async () => {
  const script = (src) => transform(src, { ...opts, ...keepBlockScoping }).code;
  // Top-level lexical bindings of a script stay off the global object.
  let r = await runScript(script('let a = 1; const b = 2; class C {} var v = 3;'));
  assert.deepEqual(['a', 'b', 'C', 'v'].map((n) => n in r.ctx), [false, false, false, true]);
  assert.equal(require('node:vm').runInContext('typeof a + typeof C', r.ctx), 'numberfunction');
  // Full lowering makes them globals.
  r = await runScript(transform('let a = 1;', { ...opts, runtimeName: '__rt' }).code);
  assert.equal('a' in r.ctx, true);

  // A block `let` shadowing a parameter in an async function.
  const shadow = 'var x = true; async function f(e, t) { if (x) { let t = new Date() } return t() }\n' +
    'var done = f(0, () => 7).then((v) => console.log(v), (e) => console.log("ERR", e.message));';
  assert.equal((await runScript(script(shadow))).log, '7');

  // Loop closures in a generator get one binding per iteration.
  const gen = 'function* g() { const fs = []; for (let i = 0; i < 3; i++) { fs.push(() => i); yield } return fs }\n' +
    'var it = g(), s; while (!(s = it.next()).done); console.log(s.value.map((f) => f()).join());';
  assert.equal((await runScript(script(gen))).log, '0,1,2');

  // The module vector.
  const mod = 'var e = {data: {q: {a: 1}}}; var out = []; async function Vn() { if (e.data) { let {q: t = {}} = e.data; for (let e in t) out.push(e) } out.push(typeof e.data) }\n' +
    'await Vn(); console.log(JSON.stringify(out));';
  assert.equal(runIdentity(mod, 'module'), '["a","object"]\n');
  const out = transform(mod, { ...opts, ...keepBlockScoping, sourceType: 'module' }).code;
  assert.equal(runIdentity(out, 'module'), '["a","object"]\n');
});

test('lowering.exclude block-scoping: closures, TDZ, nested functions, classes', async () => {
  const src = `
    var log = [];
    var fs = []; for (let i = 0; i < 3; i++) fs.push(() => i);
    for (const k in {a: 1, b: 2}) fs.push(() => k);
    for (const v of [7, 8]) fs.push(() => v);
    log.push(fs.map((f) => f()).join());
    try { x; let x = 1; } catch (e) { log.push(e.constructor.name); }
    function h() { try { return z; } catch (e) { return e.constructor.name; } }
    log.push(h()); let z = 3; log.push(h());
    try { const c = 1; c = 2; } catch (e) { log.push(e.constructor.name); }
    function* g() {
      const r = [];
      for (let i = 0; i < 3; i++) {
        r.push(function () { let fs = []; for (let j = 0; j < 2; j++) fs.push(() => i * 10 + j); return fs.map((f) => f()).join(); });
        yield i;
      }
      return r;
    }
    var it = g(), s; while (!(s = it.next()).done); log.push(s.value.map((f) => f()).join("|"));
    function outer() { let t = 5; { let t = 6; } function* inner() { { let t = 9; } yield t; } return inner().next().value; }
    log.push(outer());
    function* lab() { outer: for (let i = 0; i < 3; i++) { for (let j = 0; j < 3; j++) { if (j == 1) continue outer; if (i == 2) break outer; yield () => i + ":" + j; } } }
    log.push([...lab()].map((f) => f()).join());
    function* ret() { for (let i = 0; i < 3; i++) { const f = () => i; if (i == 1) return f; yield f; } }
    log.push([...ret()].map((f) => f()).join());
    var o = { *m() { for (let i = 0; i < 2; i++) yield () => i; }, get p() { let i = 4; return i; } };
    log.push([...o.m()].map((f) => f()).join(), o.p);
    for (var [da, db] of [[1, 2]]) {}
    log.push(da + db);
    function pg(x = 1) { var x; return x; }
    log.push(pg(), (([e, s]) => { var e = e + 1; return e + s; })([1, 2]));
    if (true) { function blockFn() { return 2; } }
    log.push(blockFn());
    function strict() { "use strict"; { function q() {} } return typeof q; }
    log.push(strict());
    async function af() {
      const out = [];
      for (const v of [1, 2, 3]) { await null; out.push(() => v); }
      let q = 1; { let q = 2; out.push(() => q); }
      return out.map((f) => f()).join() + q;
    }
    var done = af().then((v) => { log.push(v); console.log(log.join(" ")); });`;
  const original = (await runScript(src)).log;
  assert.equal(original, '0,1,2,a,b,7,8 ReferenceError ReferenceError 3 TypeError 0,1|10,11|20,21 5 0:0,1:0 0 0,1 4 3 1 4 2 undefined 1,2,3,21');
  assert.equal((await runScript(transform(src, { ...opts, ...keepBlockScoping }).code)).log, original);
});

// A destructured catch parameter is one binding per execution of the clause.
test('lowering.exclude block-scoping: destructured catch parameter in a loop', async () => {
  const body = 'var fs = []; for (let i = 0; i < 3; i++) { try { throw {v: i} } catch ({v}) { fs.push(() => v) } }\n' +
    'console.log(fs.map((f) => f()).join());';
  for (const src of [body, '"use strict";\n' + body]) {
    assert.equal((await runScript(src)).log, '0,1,2');
    assert.equal((await runScript(transform(src, { ...opts, ...keepBlockScoping }).code)).log, '0,1,2');
  }
  assert.equal(runIdentity(body, 'module'), '0,1,2\n');
  const out = transform(body, { ...opts, ...keepBlockScoping, sourceType: 'module' }).code;
  assert.equal(runIdentity(out, 'module'), '0,1,2\n');
});

// The two class regressions of the class lowering, under this profile.
test('lowering.exclude block-scoping: class methods named like outer bindings', async () => {
  const cases = [
    ['class k { k(n) { return n ? new k().k(n - 1) + 1 : 0 } static s() { return k } } var out = [new k().k(2), k.s() === k];\n' +
      'console.log(JSON.stringify(out), typeof k.prototype.k);', '[2,true] function'],
    ['var foo = 1; function bar() { return 2 } class A { foo() { return foo } bar() { return bar() } } var out = [new A().foo(), new A().bar()];\n' +
      'console.log(JSON.stringify(out), typeof foo + typeof bar);', '[1,2] numberfunction'],
  ];
  for (const [src, want] of cases) {
    assert.equal((await runScript(src)).log, want);
    assert.equal((await runScript(transform(src, { ...opts, ...keepBlockScoping }).code)).log, want);
  }
});

const keepFunctionName = { runtimeName: '__rt', lowering: { exclude: ['function-name'] }, sourceMap: false };
const keepBoth = { runtimeName: '__rt', lowering: { exclude: ['block-scoping', 'function-name'] }, sourceMap: false };

// `name`, recursion, shadowing, reassignment and what `eval`/`new Function`
// see, for every form the plugin would name: as in the source.
test('lowering.exclude function-name: names, recursion and shadowing as in the source', async () => {
  const src = `
    var log = [];
    var f = function () { return f }; var g = f; f = 1;
    log.push(g.name, g() === 1);
    var fact = function (n) { return n ? n * fact(n - 1) : 1 }; log.push(fact.name, fact(5));
    var a = () => a; log.push(a.name, a() === a);
    var o = { m() { return typeof m }, k: function () { return typeof k }, n: () => 1, 's-t': function () {},
      default: function () {}, class: function () {}, delete: function () {}, yield: function () {} };
    log.push(o.m.name, o.m(), o.k.name, o.k(), o.n.name, o['s-t'].name, o.default.name, o.class.name, o.delete.name, o.yield.name);
    var rec = { fib(n) { return n < 2 ? n : rec.fib(n - 1) + rec.fib(n - 2) } }; log.push(rec.fib.name, rec.fib(10));
    var x; x = function () {}; var y; y ||= function () {}; var z = null; z ??= () => 1; log.push(x.name, y.name, z.name);
    let lf = function () {}; const cf = () => 1; log.push(lf.name, cf.name);
    var q = async function () {}, r = function* () {}, s = async () => 1, gm = { *gm() {}, async am() {} };
    log.push(q.name, r.name, s.name, gm.gm.name, gm.am.name);
    var t = function () {}; log.push(new Function('return typeof t')());
    var u = function () { return eval('typeof u') }; log.push(u());
    var w = function () { w = 3; return w }; log.push(w(), w);
    var sh = function () { var sh = 2; return sh }; var ps = function (ps) { return ps }; log.push(sh.name, sh(), ps.name, ps(4));
    var d = function (p = d) { return p }; log.push(d.name, d() === d);
    var tl = function () { return \`\${typeof tl}\` }; log.push(tl.name, tl());
    var named = function inner() { return typeof inner }; log.push(named.name, named());
    var fs = []; for (var i of [1]) { var h = function () { return h }; fs.push(h) } log.push(fs[0].name, fs[0]() === fs[0]);
    console.log(log.join());`;
  const original = (await runScript(src)).log;
  assert.equal(original, 'f,true,fact,120,a,true,m,undefined,k,undefined,n,s-t,default,class,delete,yield,fib,55,x,y,z,lf,cf,' +
    'q,r,s,gm,am,function,function,3,3,sh,2,ps,4,d,true,tl,function,inner,function,h,true');
  for (const o of [keepFunctionName, keepBoth]) {
    assert.equal((await runScript(transform(src, { ...opts, ...o }).code)).log, original, JSON.stringify(o));
  }
  // Full lowering gives renamed names where the body uses the binding.
  const full = (await runScript(transform(src, { ...opts, runtimeName: '__rt', sourceMap: false }).code)).log;
  assert.match(full, /^f1,true,fact1,120,a1,true,m1,undefined,k1,/);
  // The same in a module.
  const m = 'export var f = () => f; export const k = { m() { return m } }; console.log(f.name, f() === f, k.m.name);';
  assert.equal(runIdentity(m, 'module'), 'f true m\n');
  assert.equal(runIdentity(transform(m, { ...opts, ...keepBoth, sourceType: 'module' }).code, 'module'), 'f true m\n');
});

// Where lowering moves a function out of the position its name is inferred
// from, or class lowering names it, `name` differs from the source, with or
// without the exclusion. `toString()` shows the lowered text.
test('lowering.exclude function-name: known name differences', async () => {
  const src = `
    var log = [];
    var { d = function () {} } = {}; var [e = () => 1] = []; function p(cb = function () {}) { return cb.name }
    log.push(d.name, e.name, p());
    var k = 'zz'; var o = { [k]: function () {}, [k + 1]() {} }; log.push(o.zz.name, o.zz1.name);
    class M { static n = () => 1; x = function () {} } log.push(M.n.name, new M().x.name);
    var K = class { m() { return K } }; var Q = class { static s = 1 }; log.push(K.name, Q.name);
    var v = function () { return 1 }; log.push(String(v));
    console.log(log.join('|'));`;
  assert.equal((await runScript(src)).log, 'd|e|cb|zz|zz1|n|x|K|Q|function () { return 1 }');
  const want = '|||||||K1|_class|function(){return 1;}';
  for (const o of [keepFunctionName, keepBoth]) {
    assert.equal((await runScript(transform(src, { ...opts, ...o }).code)).log, want, JSON.stringify(o));
  }
  const full = (await runScript(transform(src, { ...opts, runtimeName: '__rt', sourceMap: false }).code)).log;
  assert.equal(full, want.replace('function(){', 'function v(){'));
});

const keepReservedWords = { runtimeName: '__rt', lowering: { exclude: ['reserved-words'] }, sourceMap: false };
const keepAll = { runtimeName: '__rt', lowering: { exclude: ['block-scoping', 'function-name', 'reserved-words'] }, sourceMap: false };

// Identifiers spelled like ES3-only reserved words keep their names: globals
// the script declares are seen by `new Function`, `eval`, the global object
// and later scripts, and globals defined elsewhere are read under their names.
test('lowering.exclude reserved-words: names as in the source', async () => {
  const words = ['abstract', 'boolean', 'byte', 'char', 'double', 'final', 'float', 'goto', 'int', 'long', 'native',
    'short', 'synchronized', 'throws', 'transient', 'volatile'];
  const src = `
    var log = [];
    var int = 1; function double(x) { return x * 2 } var o = { byte: 3, char() { return 4 } };
    log.push(new Function('return int + double(int)')(), eval('typeof double'), typeof globalThis.int, globalThis.double === double);
    log.push(o.byte, o.char(), o['byte'], Object.keys(o).join('+'));
    function f(long, short) { try { throw long } catch (native) { var goto = native } return goto + short + final }
    log.push(f(5, 6), f.length);
    var abstract = { float: function float() { return typeof float } }; log.push(abstract.float(), abstract.float.name);
    var boolean = 7; log.push((function () { return eval('boolean') })());
    ${words.map((w) => `var ${w}_ = typeof ${w};`).join(' ')}
    console.log(log.join());`;
  const prelude = 'globalThis.final = 100;';
  const run = async (code) => {
    const r = await runScript(prelude + code);
    // A later script sees the globals.
    const later = require('node:vm').runInContext('[typeof int, typeof double, typeof abstract, typeof volatile_].join()', r.ctx);
    return r.log + ' / ' + later;
  };
  const original = await run(src);
  assert.equal(original, '3,function,number,true,3,4,3,byte+char,111,2,function,float,7 / number,function,object,string');
  for (const o of [keepReservedWords, keepAll]) {
    const out = transform(src, { ...opts, ...o }).code;
    assert.equal(await run(out), original, JSON.stringify(o));
    for (const w of words) assert.ok(!out.includes('_' + w), `${JSON.stringify(o)}: _${w}`);
  }
  // Full lowering renames them: `new Function` sees no `int`.
  const full = await run(transform(src, { ...opts, runtimeName: '__rt', sourceMap: false }).code);
  assert.match(full, /^THROW ReferenceError: int is not defined \/ undefined,undefined,undefined,undefined$/);
  // The same in a module.
  const m = 'import * as ns from "node:path"; export var int = 1; export function double() { return int * 2 } console.log(int, double(), double.name, typeof ns.join);';
  assert.equal(runIdentity(m, 'module'), '1 2 double function\n');
  assert.equal(runIdentity(transform(m, { ...opts, ...keepAll, sourceType: 'module' }).code, 'module'), '1 2 double function\n');
});

test('lowering.exclude: unknown names and wrong types are Transform errors', () => {
  for (const [lowering, msg] of [
    [{ exclude: ['transform-function-name'] }, /^unknown lowering\.exclude name "transform-function-name" \(known: block-scoping, function-name, reserved-words\)$/],
    [{ exclude: 'block-scoping' }, /^options\.lowering\.exclude must be an array of strings, got "block-scoping"$/],
    [{ exclude: ['block-scoping', 1] }, /^options\.lowering\.exclude\[1\] must be a string, got a number$/],
    [['block-scoping'], /^options\.lowering must be an object, got an array$/],
  ]) {
    assert.throws(() => transform('a', { ...opts, lowering }), (e) => {
      assert.equal(e.code, 'Transform');
      assert.match(e.message, msg);
      return true;
    });
  }
  // Absent, null or empty: full lowering.
  const v1 = transform('let a = 1', opts).code;
  for (const lowering of [undefined, null, {}, { exclude: [] }, { exclude: null }]) {
    assert.equal(transform('let a = 1', { ...opts, lowering }).code, v1);
  }
});

// Runs classic scripts one after the other in one VM context with the
// identity runtime (as `taintflow` and `__rt`); `ctx.runNext()` runs the next
// script of `codes` synchronously from inside the current one. Returns the
// log (with `THROW …` for a script that threw) and the context.
function runScripts(codes) {
  const fs = require('node:fs');
  const path = require('node:path');
  const vm = require('node:vm');
  const log = [];
  const ctx = vm.createContext({ console: { log: (...a) => log.push(a.join(' ')) } });
  vm.runInContext(fs.readFileSync(path.join(__dirname, 'fixtures', 'identity-runtime.js'), 'utf8') +
    '\nglobalThis.__rt = taintflow;', ctx);
  let next = 0;
  const runNext = () => {
    const code = codes[next++];
    try {
      vm.runInContext(code, ctx);
    } catch (e) {
      log.push(`THROW ${e.constructor.name}: ${e.message}`);
    }
  };
  ctx.runNext = runNext;
  while (next < codes.length) runNext();
  return { log: log.join('\n'), ctx };
}

const isolateAll = { ...keepAll, helperSuffix: '$h1' };

// Two different scripts that use the same helpers and temporaries, in one
// global scope: each keeps its own.
test('helperSuffix: scripts of one page do not share helpers and temporaries', () => {
  const a = 'class P { constructor(x) { this.x = x } get v() { return this.x } }\n' +
    'var {a, ...restA} = {a: 1, b: 2, c: 3}; var src = [1, 2]; const [x1, y1] = src; let za = {p: {q: "A"}}?.p?.q;\n' +
    'var tagA = () => String.raw`A${1}`; var itA = []; for (const v of [1, 2]) itA.push(v);\n' +
    'var resA = () => [new P(5).v, JSON.stringify(restA), x1 + y1, za, tagA(), itA.join()].join(" ");';
  const b = 'class Q { constructor(y) { this.y = y } get w() { return this.y * 2 } }\n' +
    'var {k, ...restB} = {k: 1, m: 9}; var src = [10, 20]; const [x2, y2] = src; let zb = {p: {q: "B"}}?.p?.q;\n' +
    'var tagB = () => String.raw`B${2}`; var itB = []; for (const v of [3]) itB.push(v);\n' +
    'var resB = () => [new Q(5).w, JSON.stringify(restB), x2 + y2, zb, tagB(), itB.join()].join(" ");';
  const check = 'console.log(resA()); console.log(resB());';
  const want = '5 {"b":2,"c":3} 3 A A1 1,2\n10 {"m":9} 30 B B2 3';
  assert.equal(runScripts([a, b, check]).log, want);
  for (const o of [{ runtimeName: '__rt', sourceMap: false }, keepBlockScoping, keepAll]) {
    const [ta, tb] = ['$h1', '$h2'].map((helperSuffix, i) => transform([a, b][i], { ...opts, ...o, helperSuffix }).code);
    assert.equal(runScripts([ta, tb, check]).log, want, JSON.stringify(o));
  }
  // Without the suffix, block scoping kept: the second `const _arr` throws.
  const [ta, tb] = [a, b].map((s) => transform(s, { ...opts, ...keepAll }).code);
  assert.match(runScripts([ta, tb, check]).log, /^THROW SyntaxError: Identifier '_src' has already been declared\n/);
  // Full lowering: the second script's `_templateObject` replaces the first's.
  const [fa, fb] = [a, b].map((s) => transform(s, { ...opts, runtimeName: '__rt', sourceMap: false }).code);
  assert.equal(runScripts([fa, fb, check]).log, want.replace('A A1', 'A B1'));
});

// A compound assignment's temporaries are top-level vars: another script
// that runs between their write and read must not change them.
test('helperSuffix: _t<n> temporaries of compound assignments', () => {
  const a = 'var arr = [10]; function ga() { return arr } ga()[runNext(), 0] += 1; console.log(arr[0]);';
  const b = 'var o2 = {q: 5}; function gb() { return o2 } gb().q += 1; console.log(o2.q);';
  assert.equal(runScripts([a, b]).log, '6\n11');
  const [ta, tb] = ['$h1', '$h2'].map((helperSuffix, i) => transform([a, b][i], { ...opts, ...isolateAll, helperSuffix }).code);
  assert.ok(ta.includes('_t1$h1') && tb.includes('_t1$h2'), ta + tb);
  assert.equal(runScripts([ta, tb]).log, '6\n11');
  const [ua, ub] = [a, b].map((s) => transform(s, { ...opts, ...keepAll }).code);
  assert.equal(runScripts([ua, ub]).log, '6\nNaN');
});

// The same script twice in one scope (same suffix): no redeclaration error,
// both runs correct.
test('helperSuffix: the same script twice', () => {
  const src = 'var n = (typeof n === "number" ? n : 0) + 1; var C = class { m() { return n } }; var {a, ...r} = {a: 1, b: n};\n' +
    'for (var [i, j] of [[1, 2]]) {} var o = {k: 1}; o.k += n; console.log(new C().m(), JSON.stringify(r), i + j, o.k, String.raw`x${n}`);';
  for (const o of [isolateAll, { runtimeName: '__rt', sourceMap: false, helperSuffix: '$h1' }]) {
    const out = transform(src, { ...opts, ...o }).code;
    assert.equal(runScripts([out, out]).log, '1 {"b":1} 3 2 x1\n2 {"b":2} 3 3 x2', JSON.stringify(o));
  }
  // User top-level names are kept (globals of the script).
  const r = runScripts([transform(src, { ...opts, ...isolateAll }).code]);
  assert.deepEqual(['n', 'C', 'r', 'i', 'j', 'o'].map((k) => k in r.ctx), [true, true, true, true, true, true]);
});

// The 8a case: `const [x, y] = arr` in two scripts with block scoping kept.
test('helperSuffix: destructuring const in two scripts', () => {
  const a = 'var arr = [1, 2]; const [x1, y1] = arr; console.log(x1 + y1);';
  const b = 'var arr = [3, 4]; const [x2, y2] = arr; console.log(x2 + y2);';
  const run = (o) => runScripts([a, b].map((s, i) => transform(s, { ...opts, ...o, helperSuffix: o.helperSuffix && `$h${i + 1}` }).code)).log;
  assert.equal(run(isolateAll), '3\n7');
  assert.equal(run(keepAll), "3\nTHROW SyntaxError: Identifier '_arr' has already been declared");
});

test('helperSuffix: modules, invalid values', () => {
  const m = 'class A {} export { A };';
  const mo = { ...opts, sourceType: 'module', sourceMap: false };
  assert.equal(transform(m, { ...mo, helperSuffix: '$h1' }).code, transform(m, mo).code);
  for (const [helperSuffix, msg] of [['', /^invalid helper suffix "": not a string of identifier characters$/],
    ['a-b', /^invalid helper suffix "a-b": not a string of identifier characters$/],
    [1, /^options\.helperSuffix must be a string, got a number$/]]) {
    assert.throws(() => transform('a', { ...opts, helperSuffix }), (e) => {
      assert.equal(e.code, 'Transform');
      assert.match(e.message, msg);
      return true;
    });
  }
  assert.equal(transform('class A {}', { ...opts, helperSuffix: null }).code, transform('class A {}', opts).code);
});

// Code evaluated by `eval` may name a block binding of the source that full
// lowering hoists to the top level: it keeps its name.
test('helperSuffix: eval and hoisted block bindings', () => {
  const src = '{ let i = 1; console.log(eval("i")) } class A {} console.log(typeof new A());';
  assert.equal(runScripts([src]).log, '1\nobject');
  const out = transform(src, { ...opts, runtimeName: '__rt', sourceMap: false, helperSuffix: '$h1' }).code;
  assert.ok(out.includes('_class_call_check$h1('), out);
  assert.equal(runScripts([out]).log, '1\nobject');
});

// Annex B.3.3: in sloppy mode code a function declared in a block is also a
// `var` of the enclosing function or script (a global for a script),
// `undefined` until the declaration is evaluated, unless that `var` would
// clash with a `let`, `const`, `class` or parameter around it. Each shape
// runs natively and lowered in one context, then a second script reads the
// globals.
test('Annex B block functions: lowered as the engine runs them', () => {
  const after = 'console.log("after", typeof g, typeof globalThis.g, typeof h, typeof globalThis.h)';
  const shapes = [
    '{ function g(){ return 1 } } console.log(g())',
    '{ function g(){ return 1 } }',
    'console.log(typeof g, typeof globalThis.g); { console.log(typeof g, typeof globalThis.g); function g(){} console.log(typeof g) }',
    'function f(){ console.log(typeof g); { function g(){ return 1 } } return g() } console.log(f())',
    '{ g = 2; function g(){} } console.log(g)',
    '{ function g(){ return h() } function h(){ return 2 } } console.log(g(), h())',
    '{ function g(){ return 1 } { function g(){ return 2 } } } console.log(g())',
    '{ function g(){ return 1 } } { function g(){ return 2 } } console.log(g())',
    'function g(){ return 0 } { function g(){ return 1 } } console.log(g())',
    '{ function g(){ return 1 } } function g(){ return 0 } console.log(g())',
    'var g = 9; { function g(){} } console.log(typeof g)',
    '{ function g(){} } g = 3; console.log(g, delete globalThis.g)',
    // if bodies, switch cases, labels, loops
    'if (true) function g(){ return 8 } console.log(g())',
    'if (true) { function g(){ return 8 } } else { function h(){} } console.log(g(), typeof h)',
    'switch (1) { case 1: function g(){ return 5 } } console.log(g())',
    'switch (1) { case 1: { function g(){ return 5 } } } console.log(g())',
    'switch (1) { case 1: let g = 0; { function g(){} } } console.log(typeof g)',
    'lbl: function g(){ return 6 } console.log(g())',
    '{ lbl: function g(){ return 7 } } console.log(g())',
    'label: { function g(){} break label; } console.log(typeof g)',
    'var r = []; for (var i = 0; i < 2; i++) { function g(){ return i } r.push(g) } console.log(r[0] === r[1], g === r[1], g())',
    'var r = []; for (let i = 0; i < 2; i++) { function g(){ return i } r.push(g) } console.log(r[0] === r[1], g === r[1], r[0](), g())',
    'var r = []; for (var k in {a: 1, b: 2}) { function h(){ return k } r.push(h()) } console.log(r.join(), h())',
    'do { function g(){ return 1 } } while (false); console.log(g())',
    'while (true) { function g(){ return 1 } break } console.log(g())',
    // generators, async functions, methods, arrows
    'function* q(){ console.log(typeof g); { function g(){ return 3 } } yield g() } console.log(q().next().value)',
    'function* q(){ for (let i = 0; i < 2; i++) { function g(){ return i } yield g } } var a = []; for (var x of q()) a.push(x); console.log(a[0](), a[1]())',
    'async function q(){ { function g(){ return 4 } } await 0; return g() } var done = q().then((v) => console.log(v))',
    'var o = { m(){ { function g(){ return 5 } } return g() } }; console.log(o.m())',
    'var a = () => { { function g(){ return 6 } } return g() }; console.log(a())',
    'var f = function g(){ { function g(){ return 1 } } return g() }; console.log(f())',
    // a let, const, class or parameter around: the block's only
    // (Not at the top level of a script: full lowering makes a top-level let a global.)
    '{ let g = 5; { function g(){} } console.log(g) } console.log(typeof g)',
    'for (let g of [1]) { function g(){} } console.log(typeof g)',
    'function f(g){ { function g(){} } return g } console.log(f(3))',
    'var a = (g) => { { function g(){} } return g }; console.log(a(1))',
    'function f(){ class g {} { function g(){} } return typeof g } console.log(f())',
    '{ class g {} { function g(){} } } console.log(typeof g)',
    'try { throw [1] } catch ([g]) { { function g(){} } console.log(typeof g) } console.log(typeof g)',
    'function f(){ let g = 1; { function g(){} } return g } console.log(f())',
    'function f(){ { function g(){} } let g = 1; return g } console.log(f())',
    // generators and async functions: the block's only
    '{ async function g(){} } console.log(typeof g)',
    '{ function* g(){} } console.log(typeof g)',
    '{ async function* g(){} } console.log(typeof g)',
    '{ async function g(){ return 1 } var done = g().then((v) => console.log(v)) } console.log(typeof g)',
    '{ function* g(){ yield 2 } console.log(g().next().value) } console.log(typeof g)',
    'function f(){ { async function g(){} } return typeof g } console.log(f())',
    'function* q(){ { async function g(){} function* h(){} } yield typeof g + typeof h } console.log(q().next().value)',
    // a plain function of the same name as an async one (one binding for the resolver)
    'async function g(){} { function g(){ return 2 } } console.log(g())',
    'function f(){ async function g(){} { function g(){ return 2 } } return g() } console.log(f())',
    'function f(){ { async function g(){} } { function g(){ return 2 } } return g() } console.log(f())',
    // a generator or async function of an enclosing block clashes (a plain one does not)
    '{ async function g(){} { function g(){ return 2 } } } console.log(typeof g)',
    '{ function* g(){} { function g(){} } } console.log(typeof g)',
    '{ async function* g(){} { function g(){} } } console.log(typeof g)',
    '{ function* g(){} { { function g(){} } } } console.log(typeof g)',
    'function f(){ { async function g(){} { function g(){ return 2 } } } return typeof g } console.log(f())',
    'function f(){ function* g(){} { function g(){ return 2 } } return g() } console.log(f())',
    // a generator or async function declared in a case clause: the switch's own, callable from every case
    'switch (1) { case 0: function* g(){ yield 3 } case 1: console.log(typeof g, g().next().value) } console.log(typeof g)',
    'var r = []; switch (2) { case 1: async function h(){ return 4 } case 2: r.push(typeof h); var done = h().then((v) => console.log("v", v)) } console.log(r.join(), typeof h)',
    'switch (1) { case 1: async function* g(){} } console.log(typeof g)',
    'function f(x){ switch (x) { case 1: return g().next().value; case 2: function* g(){ yield x } } } console.log(f(1), f(2), typeof g)',
    'function f(){ var g = 1; switch (g) { case 1: function* g(){} console.log(typeof g) } return g } console.log(f())',
    'function* q(){ switch (1) { case 1: function* g(){ yield 5 } yield g().next().value } } console.log(q().next().value, typeof g)',
    'switch (1) { case 1: function* g(){} default: function h(){ return typeof g } console.log(h()) } console.log(typeof g, typeof h)',
    'switch (1) { case 1: function* g(){} { function g(){} } } console.log(typeof g)',
    // a let around the block, nested deeper or referred to inside
    'function f(){ { let g = 5; { function g(){} } } return typeof g } console.log(f())',
    '{ let g = 5; { function g(){ return g } } console.log(g) } console.log(typeof g)',
    'function f(){ { let g = 5; { function g(){ return g } } } return typeof g } console.log(f())',
    'for (let g of [1]) { function g(){ return g } } console.log(typeof g)',
    'function f(){ { let g = 5; { function g(){ return typeof g } console.log(g()) } } } f()',
    '(function(){ { let g = 5; { function g(){ return 1 } console.log(g()) } console.log(g) } })()',
    '(function(){ { let g = 5; { function g(){ return 1 } g = 2; console.log(g) } console.log(g) } })()',
    '(function(){ { let g = 5; { function g(){} { let g = 3; console.log(g) } (function(g){ console.log(g) })(4); console.log(typeof g) } console.log(g) } })()',
    '(function(){ for (let g of [7]) { function g(){ return 1 } console.log(typeof g) } })()',
    'function f(g){ { function g(){ return 1 } console.log(typeof g, g()) } return g } console.log(f(9))',
    // strict mode code: the block's only
    'function f(){ "use strict"; { function g(){} } return typeof g } console.log(f())',
    '"use strict"; { function g(){} } console.log(typeof g)',
    'class A { m(){ { function g(){} } return typeof g } } console.log(new A().m())',
  ];
  const variants = [
    { runtimeName: '__rt', sourceMap: false },
    { runtimeName: '__rt', sourceMap: false, helperSuffix: '$h1' },
    keepBlockScoping,
  ];
  for (const src of shapes) {
    const want = runScripts([src, after]).log;
    assert.doesNotMatch(want, /THROW/, src);
    for (const o of variants) {
      const out = transform(src, { ...opts, ...o }).code;
      assert.equal(runScripts([out, after]).log, want, `${src}\n${JSON.stringify(o)}\n${out}`);
    }
  }
  // The second script sees the global.
  assert.equal(runScripts([transform('{ function g(){ return 1 } }', { ...opts, runtimeName: '__rt', sourceMap: false }).code, after]).log,
    'after function function undefined undefined');
});

// strictContext: the script is strict code without a directive; Annex B
// does not apply. Native: the same source after "use strict".
test('Annex B block functions: strictContext', () => {
  const after = 'console.log("after", typeof f, typeof globalThis.f)';
  const shapes = [
    '{ function f(){ return 1 } console.log(f()) } console.log(typeof f)',
    'function h(){ { function f(){} } return typeof f } console.log(h())',
    'var r = []; for (var i = 0; i < 2; i++) { function f(){ return i } r.push(f()) } console.log(r.join(), typeof f)',
    'switch (1) { case 1: function* f(){ yield 2 } console.log(f().next().value) } console.log(typeof f)',
    '{ async function f(){} } console.log(typeof f)',
  ];
  for (const src of shapes) {
    const want = runScripts(['"use strict";\n' + src, after]).log;
    assert.doesNotMatch(want, /THROW/, src);
    for (const o of [{ runtimeName: '__rt', sourceMap: false }, { runtimeName: '__rt', sourceMap: false, helperSuffix: '$h1' }, keepBlockScoping]) {
      const out = transform(src, { ...opts, ...o, strictContext: true }).code;
      assert.ok(!/var f[;,]/.test(out), `${src}\n${out}`);
      assert.equal(runScripts(['"use strict";\n' + out, after]).log, want, `${src}\n${JSON.stringify(o)}\n${out}`);
    }
  }
  assert.equal(runScripts(['"use strict";\n' + transform('{function f(){}} console.log(typeof f)', { ...opts, runtimeName: '__rt', sourceMap: false, strictContext: true }).code]).log, 'undefined');
});

test('Annex B block functions: modules unchanged', () => {
  const src = '{ function g(){ return 1 } console.log(g()) } console.log(typeof g, typeof globalThis.g);';
  assert.equal(runIdentity(src, 'module'), '1\nundefined undefined\n');
  const out = transform(src, { sourceType: 'module', filename: 'm.mjs', runtimeName: '__rt', sourceMap: false }).code;
  assert.ok(!out.includes('var g'), out);
  assert.equal(runIdentity(out, 'module'), '1\nundefined undefined\n');
});
