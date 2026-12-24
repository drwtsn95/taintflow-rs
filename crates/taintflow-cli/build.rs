//! Sets `TAINTFLOW_BUILD_VERSION`, the build's identity for `--version` and
//! the `serve` handshake: `<crate version>+g<commit>` from git, with
//! `-dirty.<hash>` (a hash of `git diff HEAD`) when tracked files differ
//! from the commit, or the crate version alone without git. An explicit
//! `TAINTFLOW_BUILD_VERSION` in the environment (e.g. a packaged build)
//! wins.

use std::path::{Path, PathBuf};
use std::process::Command;

#[path = "build_util.rs"]
mod build_util;
use build_util::is_own_repo;

fn git(dir: &Path, args: &[&str]) -> Option<Vec<u8>> {
    let o = Command::new("git").arg("-C").arg(dir).args(args).output().ok()?;
    o.status.success().then_some(o.stdout)
}

fn text(v: Vec<u8>) -> String {
    String::from_utf8_lossy(&v).trim().to_string()
}

/// FNV-1a, 64 bits (stable, no dependencies).
fn fnv(data: &[u8]) -> u64 {
    data.iter().fold(0xcbf2_9ce4_8422_2325, |h, &b| (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3))
}

fn main() {
    println!("cargo:rerun-if-env-changed=TAINTFLOW_BUILD_VERSION");
    let crate_version = std::env::var("CARGO_PKG_VERSION").unwrap();
    let manifest = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap());
    let root = manifest.join("../..");
    // What the output depends on: rebuild the identity when any of it, or
    // the checked-out commit, changes.
    for p in ["Cargo.toml", "Cargo.lock", "rust-toolchain.toml", "vendor", "crates/taintflow/src", "crates/taintflow/Cargo.toml",
        "crates/taintflow-transform/src", "crates/taintflow-transform/Cargo.toml", "crates/taintflow-cli/src", "crates/taintflow-cli/Cargo.toml"]
    {
        println!("cargo:rerun-if-changed={}", root.join(p).display());
    }
    if let Ok(v) = std::env::var("TAINTFLOW_BUILD_VERSION") {
        println!("cargo:rustc-env=TAINTFLOW_BUILD_VERSION={v}");
        return;
    }
    // Only the workspace's own repository: a source tree extracted inside
    // another repository must not report that repository's commit.
    let own = git(&root, &["rev-parse", "--show-toplevel"]).map(text).is_some_and(|t| is_own_repo(Path::new(&t), &root));
    let sha = if own { git(&root, &["rev-parse", "--short=12", "HEAD"]).map(text) } else { None };
    let version = match sha {
        Some(sha) if !sha.is_empty() => {
            // Watched only if present: a missing path makes cargo rerun the
            // script on every build (a packed ref has no loose file).
            let watch = |p: &str| {
                if let Some(f) = git(&root, &["rev-parse", "--git-path", p]).map(text) {
                    let f = root.join(f);
                    if f.exists() {
                        println!("cargo:rerun-if-changed={}", f.display());
                    }
                }
            };
            watch("HEAD");
            watch("index");
            watch("packed-refs");
            if let Some(r) = git(&root, &["symbolic-ref", "-q", "HEAD"]).map(text) {
                watch(&r);
            }
            match git(&root, &["diff", "HEAD", "--binary"]) {
                Some(d) if !d.is_empty() => format!("{crate_version}+g{sha}-dirty.{:08x}", fnv(&d) as u32),
                _ => format!("{crate_version}+g{sha}"),
            }
        }
        _ => crate_version,
    };
    println!("cargo:rustc-env=TAINTFLOW_BUILD_VERSION={version}");
}
