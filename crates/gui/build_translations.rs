use std::{
    env, fs,
    path::{Path, PathBuf},
};

pub fn config(gui: &Path) -> slint_build::CompilerConfiguration {
    let source = gui.join("translations/ja/LC_MESSAGES/vmstudio-gui.po");
    println!("cargo:rerun-if-changed={}", source.display());
    let root = PathBuf::from(env::var_os("OUT_DIR").unwrap()).join("translations");
    let messages = root.join("ja/LC_MESSAGES");
    fs::create_dir_all(&messages).expect("create bundled translation directory");
    let package = env::var("CARGO_PKG_NAME").unwrap();
    fs::copy(source, messages.join(format!("{package}.po"))).expect("stage Japanese catalog");
    slint_build::CompilerConfiguration::new().with_bundled_translations(root)
}
