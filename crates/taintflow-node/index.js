'use strict';
// Loads the native addon (linux-x64 in v1) and maps error results to thrown Errors.
const path = require('path');
const fs = require('fs');

function load() {
  const names = ['taintflow-transform-rs.linux-x64-gnu.node', 'taintflow-transform-rs.node'];
  for (const n of names) {
    const p = path.join(__dirname, n);
    if (fs.existsSync(p)) return require(p);
  }
  throw new Error('@taintflow/transform-rs: native addon not built for ' + process.platform + '-' + process.arch + ' (run `npm run build`)');
}
const native = load();

function fail(code, message) {
  const e = new Error(message);
  e.code = code;
  return e;
}

// Arguments are checked here, so that a wrong call throws the documented
// `.code` 'Transform' rather than napi's InvalidArg/StringExpected.
function check(source, o) {
  if (typeof source !== 'string') return 'source must be a string, got ' + describe(source);
  if (o === null || typeof o !== 'object') return 'options must be an object, got ' + describe(o);
  if (o.sourceType !== 'script' && o.sourceType !== 'module') return "options.sourceType must be 'script' or 'module', got " + describe(o.sourceType);
  if (typeof o.filename !== 'string') return 'options.filename must be a string, got ' + describe(o.filename);
  for (const k of ['sourceMap', 'wrapTryCatch']) {
    if (o[k] !== undefined && typeof o[k] !== 'boolean') return 'options.' + k + ' must be a boolean, got ' + describe(o[k]);
  }
  if (o._lowering !== undefined && o._lowering !== 'es5' && o._lowering !== 'none') return "options._lowering must be 'es5' or 'none', got " + describe(o._lowering);
  return null;
}

function describe(v) {
  if (v === null) return 'null';
  if (typeof v === 'string') return JSON.stringify(v.length > 40 ? v.slice(0, 40) + '…' : v);
  if (Buffer.isBuffer(v)) return 'a Buffer';
  return typeof v;
}

function transform(source, options) {
  const o = options;
  const bad = check(source, o);
  if (bad) throw fail('Transform', bad);
  const r = native.transformRaw(source, {
    sourceType: o.sourceType,
    filename: o.filename,
    sourceMap: o.sourceMap,
    wrapTryCatch: o.wrapTryCatch,
    lowering: o._lowering,
  });
  if (r.errorCode) {
    const e = fail(r.errorCode, r.message);
    if (r.errorCode === 'Parse') {
      e.line = r.line;
      e.column = r.column;
    }
    throw e;
  }
  return { code: r.code, map: r.map == null ? null : r.map };
}

module.exports = { transform };
