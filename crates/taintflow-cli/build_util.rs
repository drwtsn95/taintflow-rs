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

/// Whether a file (path relative to the workspace root, `/`-separated)
/// can affect the binary's output: Rust sources and manifests under
/// `crates/`, the workspace manifest and lockfile, the toolchain file and
/// everything under `vendor/`. npm lockfiles, `node_modules`, the harness
/// and docs cannot.
pub fn affects_output(path: &str) -> bool {
    if matches!(path, "Cargo.toml" | "Cargo.lock" | "rust-toolchain.toml") || path.starts_with("vendor/") {
        return true;
    }
    match path.strip_prefix("crates/") {
        Some(rest) => {
            !rest.split('/').any(|c| c == "node_modules")
                && (rest.ends_with(".rs") || rest.ends_with("/Cargo.toml"))
        }
        None => false,
    }
}
