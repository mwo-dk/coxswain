fn main() {
    has_plugins();
    static_vcruntime::metabuild();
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
