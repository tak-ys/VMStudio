#[path = "catalog.rs"]
mod catalog;
#[cfg(windows)]
#[path = "build_translations.rs"]
mod translations;

#[cfg(windows)]
fn embed_icon() {
    use std::{env, path::PathBuf, process::Command};
    println!("cargo:rerun-if-changed=app.rc");
    println!("cargo:rerun-if-changed=ui/vmstudio.ico");
    let arch = env::var("CARGO_CFG_TARGET_ARCH").unwrap();
    let sdk = find_msvc_tools::find_windows_sdk(&arch).expect("Windows SDK is required");
    let rc = sdk
        .path()
        .map(|dir| dir.join("rc.exe"))
        .find(|exe| exe.is_file())
        .expect("Windows SDK Resource Compiler (rc.exe) is required");
    let output = PathBuf::from(env::var_os("OUT_DIR").unwrap()).join("app.res");
    let status = Command::new(rc)
        .args(["/nologo", "/fo"])
        .arg(&output)
        .arg("app.rc")
        .status()
        .expect("run Windows resource compiler");
    assert!(status.success(), "failed to compile app.rc");
    println!("cargo:rustc-link-arg-bin=vmstudio-gui={}", output.display());
}

fn main() {
    #[cfg(windows)]
    embed_icon();
    catalog::check(std::path::Path::new("."));
    #[cfg(windows)]
    slint_build::compile_with_config(
        "ui/shell.slint",
        // ElementHandle-based tests also run with the default GPU renderer.
        translations::config(std::path::Path::new("."))
            .with_debug_info(std::env::var("PROFILE").as_deref() == Ok("debug")),
    )
    .expect("compile VMStudio shell");
}
