use windows_sys::Win32::Globalization::{GetUserPreferredUILanguages, MUI_LANGUAGE_NAME};

fn preferred_language() -> Option<String> {
    let mut count = 0;
    let mut size = 0;
    // Windows reports the buffer length in UTF-16 code units, including terminators.
    if unsafe {
        GetUserPreferredUILanguages(
            MUI_LANGUAGE_NAME,
            &mut count,
            std::ptr::null_mut(),
            &mut size,
        )
    } == 0
        || size == 0
    {
        return None;
    }
    let mut buffer = vec![0; size as usize];
    if unsafe {
        GetUserPreferredUILanguages(
            MUI_LANGUAGE_NAME,
            &mut count,
            buffer.as_mut_ptr(),
            &mut size,
        )
    } == 0
        || count == 0
    {
        return None;
    }
    String::from_utf16(buffer.split(|unit| *unit == 0).next()?).ok()
}

fn catalog(tag: &str) -> &'static str {
    if tag
        .split('-')
        .next()
        .is_some_and(|primary| primary.eq_ignore_ascii_case("ja"))
    {
        "ja"
    } else {
        "" // Slint selects the original English messages with the empty name.
    }
}

fn select_with(chosen: &str, mut apply: impl FnMut(&str) -> bool) -> bool {
    apply(chosen) || (!chosen.is_empty() && apply(""))
}

// False leaves Slint's current language active; the product logs this once at launch.
pub fn select() -> bool {
    let tag = std::env::var("VMSTUDIO_TEST_UI_LANGUAGE")
        .ok()
        .or_else(preferred_language);
    select_with(catalog(tag.as_deref().unwrap_or_default()), |name| {
        slint::select_bundled_translation(name).is_ok()
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn try_preferred_then_english_then_keep_the_default() {
        for (chosen, available, expected, selected) in [
            ("ja", Some("ja"), vec!["ja"], true),
            ("ja", Some(""), vec!["ja", ""], true),
            ("ja", None, vec!["ja", ""], false),
            ("", Some(""), vec![""], true),
            ("", None, vec![""], false),
        ] {
            let mut calls = Vec::new();
            assert_eq!(
                select_with(chosen, |name| {
                    calls.push(name.to_owned());
                    Some(name) == available
                }),
                selected
            );
            assert_eq!(calls, expected);
        }
    }

    #[test]
    fn only_japanese_as_primary_language_selects_the_catalog() {
        for tag in ["ja", "ja-JP", "JA-jp"] {
            assert_eq!(catalog(tag), "ja");
        }
        for tag in ["", "en-US", "fr-FR", "javanese", "en-ja"] {
            assert_eq!(catalog(tag), "");
        }
    }
}
