use swc_common::{util::take::Take, DUMMY_SP};
use swc_ecma_ast::*;
use swc_ecma_utils::IdentUsageFinder;
use swc_ecma_visit::{noop_visit_mut_type, visit_mut_pass, VisitMut, VisitMutWith};

pub fn block_scoped_functions() -> impl Pass {
    visit_mut_pass(BlockScopedFns {
        only_generators: false,
        frozen: false,
    })
}

/// taintflow-rs patch: [block_scoped_functions] inside the bodies of
/// generator functions only (not in ordinary functions nested in them), for
/// a pipeline that keeps `let` and runs `generator_block_scoping` next: the
/// `let` it makes becomes a `var` there. Elsewhere a function declared in a
/// block is left to the engine (in sloppy mode it is also a `var` of the
/// enclosing function, which a `let` would not be). Async functions must
/// already be generators.
pub fn generator_block_scoped_functions() -> impl Pass {
    visit_mut_pass(BlockScopedFns {
        only_generators: true,
        frozen: true,
    })
}

#[derive(Clone, Copy)]
struct BlockScopedFns {
    /// taintflow-rs patch: see [generator_block_scoped_functions].
    only_generators: bool,
    /// taintflow-rs patch: outside a generator function body, with
    /// `only_generators`.
    frozen: bool,
}

impl BlockScopedFns {
    /// taintflow-rs patch: visits a function's children with `frozen` set
    /// as [generator_block_scoped_functions] wants it.
    fn with_fn<T: VisitMutWith<Self>>(&mut self, is_generator: bool, n: &mut T) {
        let old = self.frozen;
        if self.only_generators {
            self.frozen = !is_generator;
        }
        n.visit_mut_children_with(self);
        self.frozen = old;
    }
}

impl VisitMut for BlockScopedFns {
    noop_visit_mut_type!(fail);

    fn visit_mut_function(&mut self, n: &mut Function) {
        let is_generator = n.is_generator;
        self.with_fn(is_generator, n);
    }

    fn visit_mut_arrow_expr(&mut self, n: &mut ArrowExpr) {
        self.with_fn(false, n);
    }

    fn visit_mut_constructor(&mut self, n: &mut Constructor) {
        self.with_fn(false, n);
    }

    fn visit_mut_block_stmt(&mut self, n: &mut BlockStmt) {
        n.visit_mut_children_with(self);
        if self.frozen {
            return;
        }

        let mut stmts = Vec::with_capacity(n.stmts.len());
        let mut extra_stmts = Vec::with_capacity(n.stmts.len());

        for stmt in n.stmts.take() {
            if let Stmt::Expr(ExprStmt { ref expr, .. }) = stmt {
                if let Expr::Lit(Lit::Str(..)) = &**expr {
                    stmts.push(stmt);
                    continue;
                }
            }

            if let Stmt::Decl(Decl::Fn(decl)) = stmt {
                if IdentUsageFinder::find(&decl.ident, &decl.function) {
                    extra_stmts.push(decl.into());
                    continue;
                }
                stmts.push(
                    VarDecl {
                        span: DUMMY_SP,
                        kind: VarDeclKind::Let,
                        decls: vec![VarDeclarator {
                            span: DUMMY_SP,
                            name: decl.ident.clone().into(),
                            init: Some(Box::new(Expr::Fn(FnExpr {
                                ident: Some(decl.ident),
                                function: decl.function,
                            }))),
                            definite: false,
                        }],
                        ..Default::default()
                    }
                    .into(),
                )
            } else {
                extra_stmts.push(stmt)
            }
        }

        stmts.append(&mut extra_stmts);

        n.stmts = stmts
    }
}

#[cfg(test)]
mod tests {
    use swc_ecma_transforms_testing::{test, test_inline};

    use super::*;

    test!(
        ::swc_ecma_parser::Syntax::default(),
        |_| block_scoped_functions(),
        hoisting,
        r#"
{
    function fn1() { fn2(); }

    fn1();

    function fn2() { }
}
"#
    );

    test!(
        ::swc_ecma_parser::Syntax::default(),
        |_| block_scoped_functions(),
        basic,
        r#"{
  function name (n) {
    return n;
  }
}

name("Steve");"#
    );

    test!(
        ::swc_ecma_parser::Syntax::default(),
        |_| block_scoped_functions(),
        basic_2,
        r#"
        {
            function foo() {
                return function bar() {
                    {
                        function baz() {}
                    }
                };
                function baz() {}
                {
                    function bar() {}
                    {
                        function bar() {}
                    }
                }
            }
        }
        "#
    );

    test!(
        ::swc_ecma_parser::Syntax::default(),
        |_| block_scoped_functions(),
        issue_271,
        "
function foo(scope) {
    scope.startOperation = startOperation;

    function startOperation(operation) {
        scope.agentOperation = operation;
    }
}
"
    );

    test!(
        ::swc_ecma_parser::Syntax::default(),
        |_| block_scoped_functions(),
        issue_288_1,
        "function components_Link_extends() { components_Link_extends = Object.assign || function \
         (target) { for (var i = 1; i < arguments.length; i++) { var source = arguments[i]; for \
         (var key in source) { if (Object.prototype.hasOwnProperty.call(source, key)) { \
         target[key] = source[key]; } } } return target; }; return \
         components_Link_extends.apply(this, arguments); }

"
    );

    test!(
        ::swc_ecma_parser::Syntax::default(),
        |_| block_scoped_functions(),
        issue_288_2,
        "function _extends() {
  module.exports = _extends = Object.assign || function (target) {
    for (var i = 1; i < arguments.length; i++) {
      var source = arguments[i];

      for (var key in source) {
        if (Object.prototype.hasOwnProperty.call(source, key)) {
          target[key] = source[key];
        }
      }
    }

    return target;
  };

  return _extends.apply(this, arguments);
}
"
    );

    test!(
        ::swc_ecma_parser::Syntax::default(),
        |_| block_scoped_functions(),
        hoisting_directives,
        "function foo() {
            'use strict';
            function _interop_require_default(obj) {
              return obj && obj.__esModule ? obj : {
                default: obj
              };
            }
        }"
    );

    test_inline!(
        ::swc_ecma_parser::Syntax::default(),
        |_| block_scoped_functions(),
        function_bodies_are_not_blocks,
        "const arrow = () => {
            function inArrow() {}
        };
        class Foo {
            constructor() {
                function inConstructor() {}
            }
        }",
        "const arrow = () => {
            function inArrow() {}
        };
        class Foo {
            constructor() {
                function inConstructor() {}
            }
        }"
    );
}
