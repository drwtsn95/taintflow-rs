//! Destructuring is lowered everywhere in deeply mixed nestings of loops with
//! pattern heads, functions with pattern parameters and blocks. (A cache of
//! statement lists found clean, keyed by address, once skipped a list built
//! later at the same address: `for (ref in o) {[a] = ref;}` was left in the
//! output.)

use swc_core::common::{sync::Lrc, FileName, SourceMap};
use swc_core::ecma::ast::{AssignTargetPat, EsVersion, Pat};
use swc_core::ecma::parser::{parse_file_as_script, EsSyntax, Syntax};
use swc_core::ecma::visit::{Visit, VisitWith};
use taintflow::{transform, Options, SourceType};

struct Patterns(usize);

impl Visit for Patterns {
    fn visit_pat(&mut self, p: &Pat) {
        if !matches!(p, Pat::Ident(_)) {
            self.0 += 1;
        }
        p.visit_children_with(self);
    }
    fn visit_assign_target_pat(&mut self, p: &AssignTargetPat) {
        self.0 += 1;
        p.visit_children_with(self);
    }
}

/// Patterns left in the instrumented output of `src`.
fn patterns_left(src: &str) -> usize {
    let out = transform(src, &Options::new(SourceType::Script, "u.js")).expect("transform");
    let cm: Lrc<SourceMap> = Default::default();
    let fm = cm.new_source_file(Lrc::new(FileName::Anon), out.code);
    let script = parse_file_as_script(&fm, Syntax::Es(EsSyntax::default()), EsVersion::latest(), None, &mut vec![])
        .expect("output parses");
    let mut v = Patterns(0);
    script.visit_with(&mut v);
    v.0
}

#[test] fn generated_nesting() {
    assert_eq!(patterns_left(include_str!("fixtures/nested-patterns.js")), 0);
}

#[test] fn pattern_heads_and_parameters() {
    for src in [
        "for ([a] in o) {  }",
        "for ([a] in o) {  } for ([a] in o) ;",
        "for (const [a] in o) { for ([a] in o) {  } } for ([a] of o) {  }",
        "function f([a]) { for ([a] in o) {  } } for ([a] in o) {  }",
        "for (var [a = 1] in o) { function f0(...[a]) { for ([a] in o) {  } } } for ([a] in o) { }",
        "class K { constructor([a]) { for ([a] in o) {  } } m([x]) { for ([a] of o) {  } } } for ([a] in o) {  }",
        "try { for ([a] in o) {  } } catch ([e]) { for ([a] in o) {  } } for ({a} of o) { }",
        "for (let {a, b} in o) { for ([a] in o) f(); { for ([a] in o) {  } } } var g = ([a] = []) => [a] = b;",
    ] {
        assert_eq!(patterns_left(src), 0, "{src}");
    }
}
