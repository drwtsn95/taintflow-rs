"use strict";
const fs = require("node:fs");
const path = require("node:path");

const OUT_DIR = path.join(__dirname, "..", "out");

function writeReport(name, report) {
    fs.mkdirSync(OUT_DIR, {recursive: true});
    const file = path.join(OUT_DIR, `${name}.json`);
    fs.writeFileSync(file, JSON.stringify(report, null, 2));
    return file;
}

/** First differing line of two multi-line strings, with context. */
function firstDiff(a, b, context = 3) {
    const la = a.split("\n"), lb = b.split("\n");
    let i = 0;
    while (i < la.length && i < lb.length && la[i] === lb[i]) i++;
    const from = Math.max(0, i - context);
    return {line: i + 1, ref: la.slice(from, i + context).join("\n"), rs: lb.slice(from, i + context).join("\n")};
}

const sum = (xs) => xs.reduce((s, x) => s + (x || 0), 0);

module.exports = {writeReport, firstDiff, sum, OUT_DIR};
