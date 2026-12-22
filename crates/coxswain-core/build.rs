//! Finds the changelog `notices::changes` reads: the full one in `docs/changelog.md` in the
//! repository, or, in a published crate (which has only the README next to Cargo.toml), the
//! README's last ten versions. Its links are relative to the folder it is in.
//!
//! Also packs the full guide (`manual`): README.md and every page under `docs/`, from the same
//! commit, deflated. A published crate has no `docs/`: its guide is empty, and the apps open the
//! guide on GitHub instead (`manual::built`).
fn main() {
    has_plugins();
    manual();
    let dir = std::path::PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap());
    let (file, base) = [
        (dir.join("../../docs/changelog.md"), "docs/"),
        (dir.join("README.md"), ""),
        (dir.join("../../README.md"), ""),
    ]
    .into_iter()
    .find(|(p, _)| p.exists())
    .expect("a changelog: docs/changelog.md or README.md");
    println!("cargo:rerun-if-changed={}", file.display());
    println!("cargo:rustc-env=COXSWAIN_CHANGELOG={}", file.display());
    println!("cargo:rustc-env=COXSWAIN_CHANGELOG_BASE={base}");
}

/// `manual.deflate` in OUT_DIR: each page's path from the repository's root, a NUL, its text, a
/// NUL; deflated at the highest level (3 MB of Markdown to under 1 MB). Pictures are left out:
/// `docs/screenshots` is some 60 MB.
fn manual() {
    let dir = std::path::PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap());
    let root = dir.join("../..");
    let mut pages = vec![];
    // Coxswain's own repository only: a vendored copy has no docs of ours above it.
    if root.join("docs/README.md").exists() && root.join("crates/coxswain-core/Cargo.toml").exists() {
        println!("cargo:rerun-if-changed={}", root.join("docs").display());
        println!("cargo:rerun-if-changed={}", root.join("README.md").display());
        pages.push("README.md".to_string());
        walk(&root, "docs", &mut pages);
    }
    pages.sort();
    let mut raw = vec![];
    for p in &pages {
        let text = std::fs::read_to_string(root.join(p)).unwrap().replace("\r\n", "\n");
        raw.extend_from_slice(p.as_bytes());
        raw.push(0);
        raw.extend_from_slice(text.as_bytes());
        raw.push(0);
    }
    let out = std::path::PathBuf::from(std::env::var("OUT_DIR").unwrap()).join("manual.deflate");
    std::fs::write(out, miniz_oxide::deflate::compress_to_vec(&raw, 10)).unwrap();
}

fn walk(root: &std::path::Path, rel: &str, out: &mut Vec<String>) {
    for e in std::fs::read_dir(root.join(rel)).unwrap() {
        let e = e.unwrap();
        let name = format!("{rel}/{}", e.file_name().to_string_lossy());
        if e.file_type().unwrap().is_dir() {
            walk(root, &name, out);
        } else if name.ends_with(".md") {
            out.push(name);
        }
    }
}

/// `cfg(has_plugins)`: the `plugins` feature, on a system with a WebAssembly engine for them.
/// OpenBSD and NetBSD have none yet (#1198): there the feature builds as if it were off, and
/// says so once (`notices`).
fn has_plugins() {
    println!("cargo:rustc-check-cfg=cfg(has_plugins)");
    let os = std::env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    if std::env::var_os("CARGO_FEATURE_PLUGINS").is_some() && os != "openbsd" && os != "netbsd" {
        println!("cargo:rustc-cfg=has_plugins");
    }
}
