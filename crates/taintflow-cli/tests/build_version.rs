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
