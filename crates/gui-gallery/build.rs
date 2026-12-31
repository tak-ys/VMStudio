#[path = "../gui/catalog.rs"]
mod catalog;
#[cfg(all(windows, feature = "gallery"))]
#[path = "../gui/build_translations.rs"]
mod translations;

fn main() {
    catalog::check(std::path::Path::new("../gui"));
    #[cfg(all(windows, feature = "gallery"))]
    slint_build::compile_with_config(
        "ui/gallery.slint",
        translations::config(std::path::Path::new("../gui")).with_debug_info(true),
    )
    .expect("compile component gallery");
}
