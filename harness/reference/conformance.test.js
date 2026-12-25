"use strict";
// The accept/reject expectations of the parser conformance fixture (the
// Rust test `parser_conformance`) are those of V8 and of Babel 7.29.
const test = require("node:test");
const assert = require("node:assert");
const path = require("node:path");
const {spawnSync} = require("node:child_process");
const babel = require("@babel/core");

const FIXTURE = path.join(__dirname, "../../crates/taintflow/tests/fixtures/parser_conformance.json");
const cases = require(FIXTURE);

const acceptsBabel = (src, sourceType) => {
    try {
        babel.parseSync(src, {sourceType, configFile: false, babelrc: false});
        return true;
    } catch {
        return false;
    }
};

// vm.SourceTextModule needs --experimental-vm-modules: modules are compiled in a child.
function acceptsV8(sources, sourceType) {
    const script = `
        const vm = require("node:vm");
        const srcs = JSON.parse(require("node:fs").readFileSync(0, "utf8"));
        const ok = srcs.map(s => { try { ${sourceType === "module" ? "new vm.SourceTextModule(s)" : "new vm.Script(s)"}; return true; } catch { return false; } });
        process.stdout.write(JSON.stringify(ok));`;
    const r = spawnSync(process.execPath, ["--experimental-vm-modules", "--no-warnings", "-e", script], {input: JSON.stringify(sources)});
    assert.equal(r.status, 0, String(r.stderr));
    return JSON.parse(r.stdout);
}

for (const sourceType of ["script", "module"]) {
    test(`parser conformance fixture: ${sourceType} verdicts are V8's and Babel's`, () => {
        const v8 = acceptsV8(cases.map(c => c.src), sourceType);
        const wrong = [];
        cases.forEach((c, i) => {
            const want = c[sourceType];
            if (v8[i] !== want) wrong.push(`V8 ${v8[i]} ${JSON.stringify(c.src)}`);
            const b = acceptsBabel(c.src, sourceType);
            if (b !== want) wrong.push(`Babel ${b} ${JSON.stringify(c.src)}`);
        });
        assert.deepEqual(wrong, []);
    });
}

test("the V8 check tells scripts from modules", () => {
    assert.deepEqual(acceptsV8(["a b", "with (o);", "export {};"], "script"), [false, true, false]);
    assert.deepEqual(acceptsV8(["a b", "with (o);", "export {};"], "module"), [false, false, true]);
});
