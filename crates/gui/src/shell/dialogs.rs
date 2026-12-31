use super::*;
use std::path::PathBuf;

mod confirmation;
mod settings;

pub(super) fn install(
    ui: &Shell,
    tx: &crate::worker::CommandSender,
    path: Option<PathBuf>,
    templates: templates::Store,
) {
    confirmation::install(ui, tx, templates.clone());
    settings::install(ui, tx, path, templates);
}
