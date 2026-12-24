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
