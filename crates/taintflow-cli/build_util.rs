//! Shared by `build.rs` and its tests.

use std::path::Path;

/// Whether `toplevel` (`git rev-parse --show-toplevel`) is the workspace
/// root `root` itself, not an enclosing repository.
pub fn is_own_repo(toplevel: &Path, root: &Path) -> bool {
    match (toplevel.canonicalize(), root.canonicalize()) {
        (Ok(a), Ok(b)) => a == b,
        _ => false,
    }
}
