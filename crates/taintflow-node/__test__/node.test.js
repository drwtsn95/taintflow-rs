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
