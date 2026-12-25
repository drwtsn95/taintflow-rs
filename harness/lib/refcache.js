"use strict";
// Babel reference results cached in harness/.cache/<sha256>.json.
// The key covers the reference itself (sha256 of the plugin tarball and of the reference
// scripts), the kind of run, the unit and the options the reference sees.
const crypto = require("node:crypto");
const fs = require("node:fs");
const path = require("node:path");
const {refTransform, refTaintOnly} = require("../reference/babel-ref.js");
const {referenceOptions} = require("../reference/options.js");

const CACHE_DIR = path.join(__dirname, "..", ".cache");
const REF_DIR = path.join(__dirname, "..", "reference");
const REF_VERSION = "babel-ref-v2"; // bump when the cache entry format changes

/** sha256 over the reference: the plugin tarball(s), then the reference scripts. */
const REF_SHA = (() => {
    const h = crypto.createHash("sha256");
    const files = fs.readdirSync(REF_DIR).filter((f) => f.endsWith(".tgz") || (f.endsWith(".js") && !f.endsWith(".test.js"))).sort();
    for (const f of files) h.update(f).update("\0").update(fs.readFileSync(path.join(REF_DIR, f))).update("\0");
    return h.digest("hex");
})();

/** JSON with sorted keys (equal objects, equal text). */
function canonical(v) {
    if (Array.isArray(v)) return `[${v.map(canonical).join(",")}]`;
    if (v && typeof v === "object") return `{${Object.keys(v).sort().map((k) => `${JSON.stringify(k)}:${canonical(v[k])}`).join(",")}}`;
    return JSON.stringify(v);
}

/**
 * kind: "full" (refTransform) | "taintOnly" (refTaintOnly); `options` as for the Node addon.
 * → {ok: true, code, map?, ms} | {ok: false, error, ms}
 */
function cachedRef(kind, source, {sourceType, filename, options}) {
    const refOptions = referenceOptions(options);
    const key = crypto.createHash("sha256")
        .update(JSON.stringify([REF_VERSION, REF_SHA, kind, sourceType, kind === "full" ? filename : "", canonical(refOptions)]))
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
        const out = kind === "full"
            ? refTransform(source, {sourceType, filename, options: refOptions})
            : refTaintOnly(source, {sourceType, options: refOptions});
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

module.exports = {cachedRef, REF_SHA};
