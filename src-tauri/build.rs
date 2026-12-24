fn main() {
    if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("gnu")
        && std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows")
    {
        prepare_webview2_loader().expect("prepare WebView2Loader.dll");
        link_manifest();
        // The manifest above already covers the app, and a second one is refused.
        let windows = tauri_build::WindowsAttributes::new_without_app_manifest();
        tauri_build::try_build(tauri_build::Attributes::new().windows_attributes(windows))
            .expect("tauri build");
        return;
    }
    tauri_build::build()
}

/// tauri-build gives the Common-Controls v6 manifest to the app only, so on
/// MinGW every test binary fails to start (STATUS_ENTRYPOINT_NOT_FOUND).
fn link_manifest() {
    let object =
        std::path::PathBuf::from(std::env::var("OUT_DIR").expect("OUT_DIR")).join("manifest.o");
    let script = object.with_extension("rc");
    std::fs::write(&script, "1 24 \"windows-gnu.manifest\"\n").expect("write manifest.rc");
    let status = std::process::Command::new("windres")
        .arg(&script)
        .arg(&object)
        .status()
        .expect("run windres (part of MinGW)");
    assert!(status.success(), "windres failed");
    println!("cargo:rerun-if-changed=windows-gnu.manifest");
    println!("cargo:rustc-link-arg={}", object.display());
}

/// Newer Cargo nests build output as `build/<package>/<hash>/out`; tauri-build
/// 2.6 still expects `build/<package>-<hash>/out`, so on MinGW it reads a folder
/// that does not exist and never copies the loader next to the executable.
fn prepare_webview2_loader() -> std::io::Result<()> {
    use std::{env, fs, path::PathBuf};

    let out_dir = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR"));
    let Some(build_dir) = out_dir.ancestors().nth(3) else {
        return Ok(());
    };
    let package_dir = build_dir.join("webview2-com-sys");
    if !package_dir.is_dir() {
        return Ok(()); // the older layout, which tauri-build handles itself
    }
    fs::create_dir_all(build_dir.join("build"))?;
    let arch = match env::var("CARGO_CFG_TARGET_ARCH").as_deref() {
        Ok("x86") => "x86",
        Ok("aarch64") => "arm64",
        _ => "x64",
    };
    for entry in fs::read_dir(package_dir)? {
        let loader = entry?
            .path()
            .join("out")
            .join(arch)
            .join("WebView2Loader.dll");
        if loader.exists() {
            let profile_dir = build_dir.parent().unwrap_or(build_dir);
            fs::copy(loader, profile_dir.join("WebView2Loader.dll"))?;
            break;
        }
    }
    Ok(())
}
