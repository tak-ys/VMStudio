use super::{FontRun, MonoFonts, Shell};
use slint::{ComponentHandle, ModelRc, VecModel};

fn is_japanese(ch: char) -> bool {
    matches!(u32::from(ch), 0x3000..=0x30ff | 0x3400..=0x9fff | 0xff01..=0xff60)
}

pub(super) fn install(ui: &Shell) {
    ui.global::<MonoFonts>().on_split(|text| {
        if !text.chars().any(is_japanese) {
            return ModelRc::default();
        }
        let mut runs = Vec::new();
        let mut start = 0;
        let mut previous = None;
        for (index, ch) in text.char_indices() {
            let japanese = is_japanese(ch);
            if let Some(group) = previous {
                if group != japanese {
                    runs.push(FontRun {
                        text: text[start..index].into(),
                        japanese: group,
                    });
                    start = index;
                }
            }
            previous = Some(japanese);
        }
        if let Some(japanese) = previous {
            runs.push(FontRun {
                text: text[start..].into(),
                japanese,
            });
        }
        ModelRc::new(VecModel::from(runs))
    });
}
