//! The repository check of `build.rs`.

#[path = "../build_util.rs"]
mod build_util;

use build_util::is_own_repo;

#[test] fn own_repo_only() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    assert!(is_own_repo(&root, &root));
    assert!(is_own_repo(&root.join("crates/.."), &root));
    // An enclosing repository, a subdirectory, a missing path: not ours.
    assert!(!is_own_repo(&root.join(".."), &root));
    assert!(!is_own_repo(&root.join("crates"), &root));
    assert!(!is_own_repo(&root.join("no-such-dir"), &root));
}

/// Only files that can change the binary's output make a build dirty.
#[test] fn dirty_check_path_filter() {
    use build_util::affects_output;
    for p in ["Cargo.toml", "Cargo.lock", "rust-toolchain.toml", "vendor/README.md", "vendor/swc_ecma_parser/src/lib.rs",
        "crates/taintflow/src/emit.rs", "crates/taintflow/tests/limit.rs", "crates/taintflow-cli/build.rs",
        "crates/taintflow-cli/build_util.rs", "crates/taintflow-node/Cargo.toml", "crates/taintflow/Cargo.toml"]
    {
        assert!(affects_output(p), "{p}");
    }
    for p in ["crates/taintflow-node/package-lock.json", "crates/taintflow-node/package.json", "crates/taintflow-node/index.js",
        "crates/taintflow-node/node_modules/x/build.rs", "harness/package-lock.json", "harness/bench.js", "README.md",
        "docs/perf.md", "LICENSE", "crates/taintflow/README.md", "src/main.rs", "xvendor/a.rs"]
    {
        assert!(!affects_output(p), "{p}");
    }
}
