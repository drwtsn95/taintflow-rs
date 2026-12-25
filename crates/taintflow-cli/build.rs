//! Sets `TAINTFLOW_BUILD_VERSION`, the build's identity for `--version` and
//! the `serve` handshake: `<crate version>+g<commit>` from git, with
//! `-dirty.<hash>` when files that affect the binary's output
//! ([`affects_output`]: Rust sources, manifests, the lockfile, the
//! toolchain file, `vendor/`) differ from the commit (a hash of their diff
//! and of new such files); other files (npm lockfiles, docs, the harness)
//! do not count, or the crate version alone without git. An explicit
//! `TAINTFLOW_BUILD_VERSION` in the environment (e.g. a packaged build)
//! wins.

use std::path::{Path, PathBuf};
use std::process::Command;

#[path = "build_util.rs"]
mod build_util;
use build_util::{affects_output, is_own_repo};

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
    // What the output depends on (the same files as the dirty check):
    // rebuild the identity when any of it, or the checked-out commit, changes.
    for p in ["Cargo.toml", "Cargo.lock", "rust-toolchain.toml", "vendor"] {
        if root.join(p).exists() {
            println!("cargo:rerun-if-changed={}", root.join(p).display());
        }
    }
    watch_sources(&root, &root.join("crates"));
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
            match dirty_hash(&root) {
                Some(h) => format!("{crate_version}+g{sha}-dirty.{h:08x}"),
                None => format!("{crate_version}+g{sha}"),
            }
        }
        _ => crate_version,
    };
    println!("cargo:rustc-env=TAINTFLOW_BUILD_VERSION={version}");
}

/// Every file under `dir` that affects the output, for `rerun-if-changed`
/// (files one by one: a directory would be scanned with its node_modules).
fn watch_sources(root: &Path, dir: &Path) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for e in entries.flatten() {
        let Ok(t) = e.file_type() else { continue };
        let path = e.path();
        let name = e.file_name();
        if t.is_dir() && name != "node_modules" && name != "target" && !name.to_string_lossy().starts_with('.') {
            watch_sources(root, &path);
        } else if t.is_file() {
            let rel = path.strip_prefix(root).unwrap_or(&path).to_string_lossy().replace('\\', "/");
            if affects_output(&rel) {
                println!("cargo:rerun-if-changed={}", path.display());
            }
        }
    }
}

/// A hash of the uncommitted changes to files that affect the output
/// (modified, staged, deleted and untracked ones); `None` if there are none.
fn dirty_hash(root: &Path) -> Option<u32> {
    let names = |args: &[&str]| -> Vec<String> {
        git(root, args)
            .map(|o| o.split(|&b| b == 0).filter(|p| !p.is_empty()).map(|p| String::from_utf8_lossy(p).into_owned()).collect())
            .unwrap_or_default()
    };
    let changed: Vec<String> = names(&["diff", "HEAD", "--name-only", "-z"]).into_iter().filter(|p| affects_output(p)).collect();
    let new: Vec<String> =
        names(&["ls-files", "--others", "--exclude-standard", "-z"]).into_iter().filter(|p| affects_output(p)).collect();
    if changed.is_empty() && new.is_empty() {
        return None;
    }
    let mut data = vec![];
    if !changed.is_empty() {
        let mut args = vec!["diff", "HEAD", "--binary", "--"];
        args.extend(changed.iter().map(String::as_str));
        data.extend(git(root, &args).unwrap_or_default());
    }
    for p in &new {
        data.extend(p.as_bytes());
        data.push(0);
        data.extend(std::fs::read(root.join(p)).unwrap_or_default());
    }
    Some(fnv(&data) as u32)
}
