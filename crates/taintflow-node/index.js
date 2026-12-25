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

// The two arguments are checked here, so that a wrong call throws the
// documented `.code` 'Transform' rather than napi's InvalidArg/StringExpected.
// The fields of `options` (sourceType, filename and the options) are read and
// checked by the addon, with the decoder shared with the server mode: own
// properties only, unknown keys ignored, `undefined`/`null` the default, a
// known key of the wrong type a 'Transform' error.
function check(source, o) {
  if (typeof source !== 'string') return 'source must be a string, got ' + describe(source);
  if (o === null || typeof o !== 'object') return 'options must be an object, got ' + describe(o);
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
  const r = native.transformRaw(source, o);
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
