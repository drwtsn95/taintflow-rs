"use strict";
// Babel reference results cached in harness/.cache/<sha256>.json.
const crypto = require("node:crypto");
const fs = require("node:fs");
const path = require("node:path");
const {refTransform, refTaintOnly} = require("../reference/babel-ref.js");

const CACHE_DIR = path.join(__dirname, "..", ".cache");
const REF_VERSION = "babel-ref-v1"; // bump when reference/ changes

/**
 * kind: "full" (refTransform) | "taintOnly" (refTaintOnly).
 * → {ok: true, code, map?, ms} | {ok: false, error, ms}
 */
function cachedRef(kind, source, {sourceType, filename}) {
    const key = crypto.createHash("sha256")
        .update(JSON.stringify([REF_VERSION, kind, sourceType, kind === "full" ? filename : ""]))
        .update("\0").update(source).digest("hex");
    const file = path.join(CACHE_DIR, `${key}.json`);
    try {
        const cached = JSON.parse(fs.readFileSync(file, "utf8"));
        // A stack overflow depends on the stack the entry was made with: retry.
        if (cached.ok || !/Maximum call stack size exceeded/.test(cached.error)) return cached;
    } catch {}
    const t = process.hrtime.bigint();
    let r;
    try {
        const out = kind === "full" ? refTransform(source, {sourceType, filename}) : refTaintOnly(source, {sourceType});
        r = {ok: true, code: out.code, map: out.map ?? null};
    } catch (e) {
        r = {ok: false, error: String(e && e.message || e).slice(0, 2000)};
    }
    r.ms = Number(process.hrtime.bigint() - t) / 1e6;
    fs.mkdirSync(CACHE_DIR, {recursive: true});
    const tmp = `${file}.${process.pid}.${Math.random().toString(36).slice(2)}`;
    fs.writeFileSync(tmp, JSON.stringify(r));
    fs.renameSync(tmp, file);
    return r;
}

module.exports = {cachedRef};
