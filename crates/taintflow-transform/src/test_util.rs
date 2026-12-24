//! Test helpers: parse as script (or module), run the passes, print compact code.
//!
//! `taint_str`: resolver → assignments_pass → taint_pass → fixer
//! (`taint_str_with`: with a given `TaintConfig`).
//! `assign_str`: resolver → assignments_pass → fixer.

use swc_core::common::comments::SingleThreadedComments;
use swc_core::common::sync::Lrc;
use swc_core::common::{FileName, Globals, Mark, SourceMap, GLOBALS};
use swc_core::ecma::ast::{EsVersion, Program};
use swc_core::ecma::codegen::{text_writer::JsWriter, Config, Emitter};
use swc_core::ecma::parser::{parse_file_as_module, parse_file_as_script, Syntax};
use swc_core::ecma::transforms::base::{fixer::fixer, resolver};

use crate::TaintConfig;

/// Transforms `src` (script) and returns compact output. Panics on parse errors.
pub fn taint_str(src: &str) -> String {
    taint_program(src).1
}

/// [`taint_str`] with a [`TaintConfig`] other than the default.
pub fn taint_str_with(src: &str, config: &TaintConfig) -> String {
    run(src, false, Some(config)).1
}

/// Like [`taint_str`], but also returns the transformed AST (for span checks).
pub fn taint_program(src: &str) -> (Program, String) {
    run(src, false, Some(&TaintConfig::default()))
}

/// [`taint_str`] for a module.
pub fn taint_module_str(src: &str) -> String {
    run(src, true, Some(&TaintConfig::default())).1
}

/// [`taint_str_with`] for a module.
pub fn taint_module_str_with(src: &str, config: &TaintConfig) -> String {
    run(src, true, Some(config)).1
}

/// Only `a op= b` lowering (no interception, no marker); one trailing `;`
/// of the compact output is dropped.
pub fn assign_str(src: &str) -> String {
    let out = run(src, false, None).1;
    out.strip_suffix(';').map(str::to_string).unwrap_or(out)
}

/// [`assign_str`] for a module.
pub fn assign_module_str(src: &str) -> String {
    let out = run(src, true, None).1;
    out.strip_suffix(';').map(str::to_string).unwrap_or(out)
}

/// `taint`: run the taint pass with this configuration.
fn run(src: &str, module: bool, taint: Option<&TaintConfig>) -> (Program, String) {
    GLOBALS.set(&Globals::new(), || {
        let cm: Lrc<SourceMap> = Default::default();
        let fm = cm.new_source_file(Lrc::new(FileName::Anon), src.to_string());
        let comments = SingleThreadedComments::default();
        let mut errors = vec![];
        let syntax = Syntax::Es(Default::default());
        let v = EsVersion::latest();
        let program = if module {
            parse_file_as_module(&fm, syntax, v, Some(&comments), &mut errors).map(Program::Module)
        } else {
            parse_file_as_script(&fm, syntax, v, Some(&comments), &mut errors).map(Program::Script)
        };
        let mut program = program.unwrap_or_else(|e| panic!("parse error: {e:?}"));
        assert!(errors.is_empty(), "parse errors: {errors:?}");

        // The facts of the source as parsed (before the resolver).
        let taint = taint.map(|config| (config, crate::SourceFacts::of(&program, config)));
        let unresolved_mark = Mark::new();
        let top_level_mark = Mark::new();
        program.mutate(resolver(unresolved_mark, top_level_mark, false));
        program.mutate(crate::assignments_pass(unresolved_mark));
        if let Some((config, facts)) = &taint {
            program.mutate(crate::taint_pass(&comments, unresolved_mark, config, facts));
        }
        program.mutate(fixer(Some(&comments)));

        let mut buf = vec![];
        {
            let mut emitter = Emitter {
                cfg: Config::default().with_minify(true),
                cm: cm.clone(),
                comments: Some(&comments),
                wr: JsWriter::new(cm.clone(), "\n", &mut buf, None),
            };
            emitter.emit_program(&program).expect("codegen");
        }
        (program, String::from_utf8(buf).expect("utf8"))
    })
}
