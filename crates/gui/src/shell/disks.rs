use super::{DiskField, Messages};
use vmstudio_domain::{
    storage::{DiskSizes, MAX_GIB},
    DiskLimit,
};

pub(super) fn field(text: &Messages, limit: DiskLimit) -> DiskField {
    let Some(n) = limit.gib() else {
        return DiskField {
            display: text.invoke_unknown(),
            reason: text.invoke_refresh_disk(),
            ..Default::default()
        };
    };
    let display = match limit {
        DiskLimit::VersionDefault(_) => text.invoke_default_gib(n.to_string().into()).to_string(),
        _ => format!("{n} GiB"),
    };
    DiskField {
        value: n.to_string().into(),
        display: display.into(),
        reason: if n >= MAX_GIB {
            text.invoke_disk_limit()
        } else {
            "".into()
        },
    }
}

pub(super) fn sizes(storage: &str, overlay: &str) -> Option<DiskSizes> {
    fn parse(s: &str) -> Option<u64> {
        if s.is_empty() || !s.bytes().all(|c| c.is_ascii_digit()) {
            return None;
        }
        s.parse().ok()
    }
    Some(DiskSizes {
        storage: parse(storage)?,
        overlay: parse(overlay)?,
    })
}

pub(super) fn branch_message(text: &Messages, row: &super::RowInfo, supported: bool) -> String {
    if supported {
        text.invoke_branch_inherited(row.storage.display.clone(), row.overlay.display.clone())
            .to_string()
    } else {
        text.invoke_branch_consequence().to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_the_axis_at_or_above_the_product_limit_is_disabled() {
        crate::presentation::with_japanese_text(|text| {
            for n in [32, 33, 1024, u64::MAX] {
                let data = field(text, DiskLimit::Explicit(n));
                let system = field(text, DiskLimit::VersionDefault(10));
                assert_eq!(data.value.as_str(), n.to_string());
                assert_eq!(
                    data.reason.as_str(),
                    "VMStudio で指定できる上限(32 GiB)に達しています。"
                );
                assert!(system.reason.is_empty());
                let old = sizes(&data.value, &system.value).unwrap();
                let next = sizes(&data.value, "11").unwrap();
                assert!(next.growth_from(old).is_some());
            }
            assert!(field(text, DiskLimit::Explicit(31)).reason.is_empty());
        });
    }
}
