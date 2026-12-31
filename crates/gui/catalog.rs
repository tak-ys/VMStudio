use std::collections::{BTreeMap, BTreeSet};
use std::{env, fs, path::Path};

// Keep entries on one line, including escaped newlines. English and Japanese share
// numbered placeholders. All calls have an explicit context.
fn quoted(input: &str) -> (&str, &str) {
    let input = input
        .trim_start()
        .strip_prefix('"')
        .expect("expected quoted text");
    let mut escape = false;
    for (i, c) in input.char_indices() {
        if !escape && c == '"' {
            return (&input[..i], input[i + 1..].trim_start());
        }
        escape = !escape && c == '\\';
    }
    panic!("unterminated catalog text")
}

fn slots(s: &str) -> BTreeSet<&str> {
    s.split('{')
        .skip(1)
        .map(|part| part.split_once('}').expect("unterminated placeholder").0)
        .collect()
}

pub fn check(gui: &Path) {
    let path = gui.join("translations/ja/LC_MESSAGES/vmstudio-gui.po");
    println!("cargo:rerun-if-changed={}", path.display());
    let po = fs::read_to_string(path).unwrap().replace("\r\n", "\n");
    let mut entries = BTreeMap::new();
    for block in po.split("\n\n").filter(|b| !b.trim().is_empty()) {
        assert!(
            !block
                .lines()
                .any(|l| l.starts_with("#,") && l.split([',', ' ']).any(|s| s == "fuzzy")),
            "fuzzy translation: {block}"
        );
        let field = |prefix: &str| {
            block
                .lines()
                .find_map(|l| l.strip_prefix(prefix))
                .map(|s| quoted(s).0)
        };
        let id = field("msgid ").expect("missing msgid");
        if id.is_empty() {
            continue;
        }
        let plural = field("msgid_plural ");
        let ja = field(if plural.is_some() {
            "msgstr[0] "
        } else {
            "msgstr "
        })
        .expect("missing translation");
        assert!(!ja.is_empty(), "empty Japanese translation for {id}");
        for form in std::iter::once(id).chain(plural) {
            assert_eq!(slots(form), slots(ja), "placeholder mismatch for {form}");
        }
        assert!(
            entries
                .insert(
                    (field("msgctxt ").expect("missing context"), id),
                    (ja, plural)
                )
                .is_none(),
            "duplicate: {id}"
        );
    }

    let ui = gui.join("ui");
    println!("cargo:rerun-if-changed={}", ui.display());
    for item in fs::read_dir(&ui).unwrap() {
        let path = item.unwrap().path();
        if path.extension().is_none_or(|e| e != "slint") {
            continue;
        }
        let source = fs::read_to_string(&path).unwrap();
        for call in source.split("@tr(").skip(1) {
            let (context, tail) = quoted(call);
            let (id, tail) = quoted(
                tail.strip_prefix("=>")
                    .expect("missing translation context"),
            );
            let plural = tail.strip_prefix('|').map(|rest| quoted(rest).0);
            let entry = entries.get(&(context, id)).unwrap_or_else(|| {
                panic!("{}: missing Japanese translation for {id}", path.display())
            });
            assert_eq!(entry.1, plural, "plural source mismatch for {id}");
        }
    }

    // Linux unit tests exercise the same presentation decisions without a Windows
    // window. Only the test binary uses this adapter to the checked-in Japanese PO.
    if env::var("CARGO_CFG_TARGET_OS").unwrap() != "windows"
        && matches!(
            env::var("CARGO_PKG_NAME").unwrap().as_str(),
            "vmstudio-gui" | "vmstudio-ux"
        )
    {
        let source = fs::read_to_string(ui.join("messages.slint")).unwrap();
        let mut rust = String::from("#[allow(dead_code)] impl Catalog<'_> {\n");
        for function in source.split("public pure function ").skip(1) {
            let (name, tail) = function.split_once('(').unwrap();
            let (params, body) = tail.split_once(')').unwrap();
            let call = body.split_once("@tr(").unwrap().1;
            let (context, tail) = quoted(call);
            let (id, _) = quoted(tail.strip_prefix("=>").unwrap());
            let (ja, plural) = entries[&(context, id)];
            let mut text = ja.to_owned();
            let mut signature = String::new();
            let mut n = 0;
            for param in params.split(',').filter(|s| !s.is_empty()) {
                let (arg, ty) = param.split_once(':').expect("expected name: type");
                let ty = ty.trim();
                let arg = arg.trim().replace('-', "_");
                let rust_type = if ty == "int" { "i32" } else { "TestText" };
                signature.push_str(&format!(", {arg}: {rust_type}"));
                let slot = if plural.is_some() && arg == "count" {
                    "{n}".into()
                } else {
                    let slot = format!("{{{n}}}");
                    n += 1;
                    slot
                };
                text = text.replace(&slot, &format!("{{{arg}}}"));
            }
            let result = if params.is_empty() {
                format!("\"{text}\".to_owned()")
            } else {
                format!("format!(\"{text}\")")
            };
            rust.push_str(&format!(
                "pub fn invoke_{}(&self{signature}) -> TestText {{ ({result}).into() }}\n",
                name.replace('-', "_")
            ));
        }
        rust.push_str("}\n");
        fs::write(
            Path::new(&env::var_os("OUT_DIR").unwrap()).join("catalog_test.rs"),
            rust,
        )
        .unwrap();
    }
}
