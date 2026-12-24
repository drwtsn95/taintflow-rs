"use strict";
// Babel reference pipeline: @babel/preset-env {modules:false}, then the taintflow babel plugin
// with the assignment transform; the reference does not wrap in try/catch.
//
// Options (camelCase, as the Node addon takes them) are applied by `options.js`: the
// taintflow plugin instance and any extra passes for a given options object.
const babel = require("@babel/core");
const {pipelineFor} = require("./options.js");
const assignmentsPlugin = require("./plugin-transform-assignments.js").default;

function refTransform(source, {sourceType, filename, options}) {
    const p = pipelineFor(options);
    const es5 = babel.transformSync(source, {
        filename,
        sourceMaps: false,
        sourceType,
        ...(p.parserOpts && {parserOpts: p.parserOpts}),
        compact: true,
        minified: true,
        babelrc: false,
        configFile: false,
        plugins: [...p.pre, ...p.lowering],
        presets: [[require.resolve("@babel/preset-env"), {modules: false, ...(p.envExclude.length ? {exclude: p.envExclude} : {})}]],
        cwd: __dirname,
        code: false,
        ast: true,
    });
    if (!es5 || !es5.ast) throw new Error("AST after ES5 transpilation is null or undefined");
    const result = babel.transformFromAstSync(es5.ast, undefined, {
        plugins: [assignmentsPlugin, p.taintflowItem(source, sourceType)],
        filename,
        sourceMaps: true,
        sourceType,
        compact: true,
        minified: true,
        babelrc: false,
        configFile: false,
        cloneInputAst: false,
    });
    if (typeof result?.code !== "string") throw new Error("non-string code in transformFromAstSync result");
    return {code: result.code, map: result.map};
}

function refTaintOnly(source, {sourceType, options}) {
    const p = pipelineFor(options);
    const result = babel.transformSync(source, {
        plugins: [...p.pre, assignmentsPlugin, p.taintflowItem(source, sourceType)],
        sourceType,
        ...(p.parserOpts && {parserOpts: p.parserOpts}),
        compact: true,
        minified: true,
        babelrc: false,
        configFile: false,
    });
    if (typeof result?.code !== "string") throw new Error("non-string code in transformSync result");
    return {code: result.code};
}

module.exports = {refTransform, refTaintOnly};
