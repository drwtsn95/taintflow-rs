"use strict";
// The Rust addon under test, with timing.
const addon = require("../../crates/taintflow-node");

/** → {ok: true, code, map, ms} | {ok: false, error, errorCode, ms} */
function rs(source, opts) {
    const t = process.hrtime.bigint();
    try {
        const out = addon.transform(source, opts);
        return {ok: true, code: out.code, map: out.map, ms: Number(process.hrtime.bigint() - t) / 1e6};
    } catch (e) {
        return {ok: false, error: String(e.message).slice(0, 2000), errorCode: e.code, ms: Number(process.hrtime.bigint() - t) / 1e6};
    }
}

module.exports = {rs};
