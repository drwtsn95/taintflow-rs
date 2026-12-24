"use strict";
// Corpus units: every `*.js` file and every inline JS `<script>` of every `*.html`.
const fs = require("node:fs");
const path = require("node:path");
const acorn = require("acorn");

// The corpus (JS files and HTML pages): `$TAINTFLOW_CORPUS`. Scripts that need it exit if it is unset.
const DEFAULT_ROOT = process.env.TAINTFLOW_CORPUS || null;
// Unit ids of real-site bundles: `$TAINTFLOW_SITES_RE`, default `^sites-`.
const SITES_RE = new RegExp(process.env.TAINTFLOW_SITES_RE || "^sites-");

function requireRoot(root) {
    if (!root) {
        console.error("TAINTFLOW_CORPUS is not set: point it at a directory of JS files and HTML pages.");
        process.exit(2);
    }
    return root;
}

// HTML spec "JavaScript MIME type essence match" (exact, ASCII case-insensitive).
const JS_MIME = new Set([
    "application/ecmascript", "application/javascript", "application/x-ecmascript",
    "application/x-javascript", "text/ecmascript", "text/javascript", "text/javascript1.0",
    "text/javascript1.1", "text/javascript1.2", "text/javascript1.3", "text/javascript1.4",
    "text/javascript1.5", "text/jscript", "text/livescript", "text/x-ecmascript", "text/x-javascript",
]);

function walk(dir, out = []) {
    for (const e of fs.readdirSync(dir, {withFileTypes: true})) {
        const p = path.join(dir, e.name);
        if (e.isDirectory()) walk(p, out);
        else if (e.isFile() && /\.(js|html)$/.test(e.name)) out.push(p);
    }
    return out;
}

function attr(attrs, name) {
    const m = new RegExp(`(?:^|\\s)${name}\\s*=\\s*(?:"([^"]*)"|'([^']*)'|([^\\s"'>]+))`, "i").exec(attrs);
    if (!m) return new RegExp(`(?:^|\\s)${name}(?=\\s|/|$)`, "i").test(attrs) ? "" : null;
    return m[1] ?? m[2] ?? m[3];
}

/** Classifies a <script> `type` attribute: "script" | "module" | null (not JS). */
function scriptKind(type) {
    if (type === null) return "script";
    const t = type.trim().toLowerCase();
    if (t === "") return "script";
    if (t === "module") return "module";
    return JS_MIME.has(t) ? "script" : null;
}

/**
 * End of a script element's text starting at `from`, following the HTML
 * tokenizer's script data states (`<!--` escaped / `<script` double-escaped:
 * `var s = "<!--<script>"; … "</script>"` does not end the element).
 * → {end, next} (`end` = start of the end tag, `next` = after it).
 */
function scriptDataEnd(html, from) {
    const re = /<!--|-->|<\/script(?=[\s/>])|<script(?=[\s/>])/gi;
    re.lastIndex = from;
    let state = "data", m;
    while ((m = re.exec(html))) {
        const t = m[0].toLowerCase();
        if (t === "<!--") {
            if (state === "data") state = "escaped";
            // `<!--` can share its dashes with `-->` (`<!-->`): the spec does that too.
            re.lastIndex = m.index + 2;
        } else if (t === "-->") {
            if (state !== "data") state = "data";
        } else if (t === "<script") {
            if (state === "escaped") state = "double";
        } else if (state === "double") {
            state = "escaped";
        } else {
            const close = html.indexOf(">", m.index);
            return {end: m.index, next: close < 0 ? html.length : close + 1};
        }
    }
    return {end: html.length, next: html.length};
}

function htmlScripts(html) {
    const out = [];
    const re = /<script\b([^>]*)>/gi;
    let m, index = 0;
    while ((m = re.exec(html))) {
        // `<script …/>` inside <svg> is foreign content: a complete, empty element.
        if (/\/\s*$/.test(m[1]) && html.lastIndexOf("<svg", m.index) > html.lastIndexOf("</svg", m.index)) {
            out.push({index: index++, attrs: m[1], body: "", foreign: true});
            continue;
        }
        const {end, next} = scriptDataEnd(html, re.lastIndex);
        out.push({index: index++, attrs: m[1], body: html.slice(re.lastIndex, end)});
        re.lastIndex = next;
    }
    return out;
}

function walkCaseJson(dir, out = []) {
    for (const e of fs.readdirSync(dir, {withFileTypes: true})) {
        const p = path.join(dir, e.name);
        if (e.isDirectory()) walkCaseJson(p, out);
        else if (e.name === "case.json") out.push(p);
    }
    return out;
}

function decode(buf, label = "utf-8") {
    // A BOM wins over the declared charset (HTML "decode" algorithm); the BOM
    // itself stays in the text (the transforms must handle it).
    if (buf[0] === 0xef && buf[1] === 0xbb && buf[2] === 0xbf) return buf.toString("utf8");
    try {
        return new TextDecoder(label).decode(buf);
    } catch {
        return buf.toString("utf8");
    }
}

/** Decodes an HTML file by its `<meta charset>` (default UTF-8), like the browser would. */
function readHtml(file) {
    const buf = fs.readFileSync(file);
    const head = buf.subarray(0, 4096).toString("latin1");
    const m = /<meta[^>]+charset\s*=\s*["']?\s*([\w-]+)/i.exec(head);
    const label = m ? m[1].toLowerCase() : "utf-8";
    try {
        return new TextDecoder(label).decode(buf);
    } catch {
        return buf.toString("utf8");
    }
}

function resolveRef(htmlFile, ref) {
    if (!ref || /^[a-z][a-z0-9+.-]*:|^\/\//i.test(ref)) return null;
    ref = ref.replace(/[?#].*$/, "");
    try { ref = decodeURI(ref); } catch {}
    // Root-relative refs are resolved against the case directory (the HTML's directory).
    return path.resolve(path.dirname(htmlFile), ref.replace(/^\//, ""));
}

function hasTopLevelImportExport(source) {
    if (!/\b(import|export)\b/.test(source)) return false;
    let ast;
    try {
        ast = acorn.parse(source, {ecmaVersion: "latest", sourceType: "module", allowHashBang: true});
    } catch {
        return false;
    }
    return ast.body.some((n) => /^(Import|Export)/.test(n.type));
}

/**
 * Lists all units (cheap metadata; sources are read lazily by `units`).
 * Returns {units: [{id, file, index?, sourceType, size}], skipped: [{id, reason}]}.
 */
function listUnits(root = DEFAULT_ROOT) {
    requireRoot(root);
    const files = walk(root).sort();
    const moduleFiles = new Set();
    // Script encodings the browser would use: `<script charset>` or the case's
    // served Content-Type (`case.json` responses); default UTF-8.
    const charsets = new Map();
    for (const cj of files.length ? walkCaseJson(root) : []) {
        let c;
        try { c = JSON.parse(fs.readFileSync(cj, "utf8")); } catch { continue; }
        for (const [rel, r] of Object.entries(c.responses || {})) {
            const ct = (r.headers || {})["content-type"] || "";
            const m = /charset\s*=\s*([\w-]+)/i.exec(ct);
            if (m) charsets.set(path.resolve(path.dirname(cj), rel), m[1].toLowerCase());
        }
    }
    const units = [];
    const skipped = [];
    for (const f of files.filter((f) => f.endsWith(".html"))) {
        const html = readHtml(f);
        for (const s of htmlScripts(html)) {
            const kind = scriptKind(attr(s.attrs, "type"));
            const src = attr(s.attrs, "src");
            const id = `${path.relative(root, f)}#script${s.index}`;
            if (s.foreign) {
                skipped.push({id, reason: "SVG <script/> (foreign content, empty)"});
                continue;
            }
            if (src !== null) {
                const cs = attr(s.attrs, "charset");
                const r = resolveRef(f, src);
                if (cs && r && !charsets.has(r)) charsets.set(r, cs.trim().toLowerCase());
                if (kind === "module") {
                    const r = resolveRef(f, src);
                    if (r) moduleFiles.add(r);
                }
                continue;
            }
            if (kind === null) {
                skipped.push({id, reason: `not JS: type=${JSON.stringify(attr(s.attrs, "type"))}`});
                continue;
            }
            units.push({id, file: f, index: s.index, sourceType: kind, size: Buffer.byteLength(s.body)});
        }
        const lre = /<link\b([^>]*)>/gi;
        let m;
        while ((m = lre.exec(html))) {
            if ((attr(m[1], "rel") || "").toLowerCase().split(/\s+/).includes("modulepreload")) {
                const r = resolveRef(f, attr(m[1], "href"));
                if (r) moduleFiles.add(r);
            }
        }
    }
    for (const f of files.filter((f) => f.endsWith(".js"))) {
        const size = fs.statSync(f).size;
        units.push({id: path.relative(root, f), file: f, sourceType: moduleFiles.has(f) ? "module" : null, size,
            charset: charsets.get(f)});
    }
    return {units, skipped};
}

/** Reads a unit's source; for `.js` decides sourceType when not forced by an HTML reference. */
function loadUnit(u) {
    if (u.index !== undefined) {
        const html = readHtml(u.file);
        const s = htmlScripts(html).find((s) => s.index === u.index);
        return {id: u.id, source: s.body, sourceType: u.sourceType};
    }
    const source = decode(fs.readFileSync(u.file), u.charset);
    const sourceType = u.sourceType ?? (hasTopLevelImportExport(source) ? "module" : "script");
    return {id: u.id, source, sourceType};
}

/** All units of the corpus: {id, source, sourceType}. */
async function* units(root = DEFAULT_ROOT) {
    requireRoot(root);
    for (const u of listUnits(root).units) yield loadUnit(u);
}

module.exports = {units, listUnits, loadUnit, htmlScripts, scriptKind, DEFAULT_ROOT, SITES_RE};
