"use strict";
// Block scoping of generator and async function bodies, for a preset-env run that
// excludes `transform-block-scoping`.
//
// Regenerator hoists every declaration of a generator (or async) function body to one
// `var` list without renaming them: with `let`/`const` kept, a block's `let t` would
// shadow a parameter or an outer `t` in the whole function, and closures created in a
// loop would share one binding. This plugin runs `@babel/plugin-transform-block-scoping`
// (the copy preset-env uses) over the body of each generator or async function, when the
// main traversal enters it (before any preset-env plugin acts inside it), skipping the
// functions nested in it. A nested generator or async function is handled when the
// traversal reaches it.
const path = require("node:path");
const babel = require("@babel/core");

const ENV_DIR = path.dirname(require.resolve("@babel/preset-env/package.json"));
const blockScoping = require(require.resolve("@babel/plugin-transform-block-scoping", {paths: [ENV_DIR]})).default;

module.exports = function generatorBodyScoping(api) {
    const inner = blockScoping(api, {});
    const visitor = babel.traverse.visitors.merge([{Function(p) { p.skip(); }}, inner.visitor]);
    return {
        name: "generator-body-scoping",
        visitor: {
            Function(p, state) {
                if (p.node.generator || p.node.async) p.traverse(visitor, state);
            },
        },
    };
};
