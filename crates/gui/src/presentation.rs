#[cfg(windows)]
pub(crate) use crate::shell::Messages as Catalog;
#[cfg(all(test, not(windows)))]
pub(crate) struct Catalog<'a>(std::marker::PhantomData<&'a ()>);
// Mirror the Slint string conversions used at this boundary in headless Linux tests.
#[cfg(all(test, not(windows)))]
pub(crate) struct TestText(String);

#[cfg(all(test, not(windows)))]
impl From<String> for TestText {
    fn from(value: String) -> Self {
        Self(value)
    }
}
#[cfg(all(test, not(windows)))]
impl From<&str> for TestText {
    fn from(value: &str) -> Self {
        Self(value.to_owned())
    }
}
#[cfg(all(test, not(windows)))]
impl std::ops::Deref for TestText {
    type Target = String;
    fn deref(&self) -> &Self::Target {
        &self.0
    }
}
#[cfg(all(test, not(windows)))]
impl std::fmt::Display for TestText {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.fmt(formatter)
    }
}
#[cfg(all(test, not(windows)))]
include!(concat!(env!("OUT_DIR"), "/catalog_test.rs"));

#[cfg(test)]
pub(crate) fn with_japanese_text(test: impl FnOnce(&Catalog<'_>)) {
    #[cfg(windows)]
    {
        use slint::ComponentHandle;
        let ui = crate::shell::visual_states::offscreen_shell();
        slint::select_bundled_translation("ja").unwrap();
        test(&ui.global::<Catalog>());
    }
    #[cfg(not(windows))]
    test(&Catalog(std::marker::PhantomData));
}

pub mod failure;
use vmstudio_app::controller::VmRow;
use vmstudio_domain::{Operation, State, UnknownReason};

#[derive(Debug, PartialEq, Eq)]
pub enum Tone {
    Stopped,
    Busy,
    Running,
    Unknown,
    Created,
}
pub fn tone(row: &VmRow) -> Tone {
    match (row.processing, row.state, row.details.created) {
        (Some(_), _, _) => Tone::Busy,
        (_, State::Running, _) => Tone::Running,
        (_, State::Unknown, _) => Tone::Unknown,
        (_, State::Stopped, true) => Tone::Created,
        _ => Tone::Stopped,
    }
}
pub fn status(text: &Catalog<'_>, row: &VmRow) -> String {
    if let Some(op) = row.processing {
        if row.state == State::Unknown {
            return text.invoke_status_waiting().to_string();
        }
        return match op {
            Operation::Create => text.invoke_status_creating().to_string(),
            Operation::Delete => text.invoke_status_deleting().to_string(),
            Operation::Checkpoint => text.invoke_status_saving().to_string(),
            Operation::Start => text.invoke_status_starting().to_string(),
            Operation::GrowDisks => text.invoke_status_growing().to_string(),
            Operation::SetNetwork => text.invoke_status_network().to_string(),
            Operation::Branch => text.invoke_status_branching().to_string(),
            Operation::Stop => text.invoke_status_stopping().to_string(),
        };
    }
    match row.state {
        State::Frozen => text.invoke_status_frozen().to_string(),
        State::Absent => text.invoke_status_absent().to_string(),
        State::Running => text.invoke_status_running().to_string(),
        State::Unknown => text.invoke_status_unknown().to_string(),
        State::Stopped if row.details.created => text.invoke_status_created().to_string(),
        State::Stopped => text.invoke_status_stopped().to_string(),
    }
}
pub fn state_reason(text: &Catalog<'_>, row: &VmRow) -> String {
    if row.uncertain {
        return text.invoke_reason_uncertain().to_string();
    }
    if row.timed_out {
        return text.invoke_reason_timeout().to_string();
    }
    if matches!(row.state, State::Frozen | State::Stopped) {
        if !row.lineage_complete {
            return text.invoke_reason_lineage().to_string();
        }
        if !row.children.is_empty() {
            return text.invoke_reason_children().to_string();
        }
    }
    if row.state != State::Unknown {
        return String::new();
    }
    match row.details.unknown_reason {
        Some(UnknownReason::Unreachable) => text.invoke_reason_unreachable().to_string(),
        Some(UnknownReason::ListFailed) => text.invoke_reason_list().to_string(),
        None => text.invoke_reason_no_state().to_string(),
    }
}

pub fn local_minute(year: u16, month: u16, day: u16, hour: u16, minute: u16) -> String {
    format!("{year:04}/{month:02}/{day:02} {hour:02}:{minute:02}")
}
use vmstudio_app::checkpoints::SourceCheckpoints;

pub fn checkpoint_size(bytes: u128) -> String {
    if bytes >= 1_000_000_000 {
        format!("{:.1} GB", bytes as f64 / 1e9)
    } else if bytes > 0 && bytes < 50_000 {
        format!("{bytes} B")
    } else {
        format!("{:.1} MB", bytes as f64 / 1e6)
    }
}

pub fn delete_consequences(text: &Catalog<'_>, checkpoint_note: &str) -> String {
    let first = text.invoke_delete_disk();
    let last = text.invoke_delete_descendants();
    [first.as_str(), checkpoint_note, last.as_str()]
        .into_iter()
        .filter(|line| !line.is_empty())
        .collect::<Vec<_>>()
        .join("\n")
}

pub fn confirmation(text: &Catalog<'_>, group: &SourceCheckpoints) -> String {
    if group.ids.is_empty() {
        return String::new();
    }
    let bytes = group.known_bytes;
    let size = if !group.unknown_size {
        checkpoint_size(bytes)
    } else {
        // Round down: the displayed lower bound cannot exceed the known byte count.
        let known = if bytes < 100_000 {
            format!("{bytes} B")
        } else {
            let (unit, label) = if bytes >= 1_000_000_000 {
                (1_000_000_000, "GB")
            } else {
                (1_000_000, "MB")
            };
            format!("{}.{} {label}", bytes / unit, (bytes % unit) / (unit / 10))
        };
        text.invoke_at_least(known.into()).to_string()
    };
    text.invoke_deleting_checkpoints(group.ids.len().try_into().unwrap_or(i32::MAX), size.into())
        .to_string()
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn distinguishes_pending_unknown_created_and_stopped() {
        with_japanese_text(|text| {
            let mut row = VmRow {
                name: "vmstudio-status".into(),
                state: State::Stopped,
                details: Default::default(),
                network_editable: false,
                children: vec![],
                lineage_complete: true,
                processing: None,
                uncertain: false,
                timed_out: false,
                offered: &[],
            };
            assert_eq!(
                (tone(&row), status(text, &row)),
                (Tone::Stopped, "停止中".into())
            );
            row.details.created = true;
            assert_eq!(
                (tone(&row), status(text, &row)),
                (Tone::Created, "未起動".into())
            );
            assert_eq!(state_reason(text, &row), "");
            row.processing = Some(Operation::Start);
            row.state = State::Unknown;
            row.timed_out = true;
            assert_eq!(
                (tone(&row), status(text, &row)),
                (Tone::Busy, "処理中: 応答待ち".into())
            );
            assert!(state_reason(text, &row).contains("終了を待っています"));
            row.processing = None;
            row.timed_out = false;
            row.details.unknown_reason = Some(UnknownReason::ListFailed);
            assert_eq!(
                (tone(&row), status(text, &row)),
                (Tone::Unknown, "状態不明".into())
            );
            assert!(state_reason(text, &row).contains("一覧の取得に失敗"));
            assert_eq!(local_minute(2024, 2, 29, 0, 7), "2024/02/29 00:07");
        });
    }

    #[test]
    fn confirm_known_and_unknown_sizes() {
        with_japanese_text(|text| {
            assert!(confirmation(text, &SourceCheckpoints::default()).is_empty());
            let mut group = SourceCheckpoints {
                ids: ["a", "b", "c"].into_iter().map(String::from).collect(),
                known_bytes: 5,
                unknown_size: true,
                ..Default::default()
            };
            assert_eq!(
                confirmation(text, &group),
                "この VM のチェックポイント 3 件(5 B 以上)も削除されます。"
            );
            group.known_bytes = 45_799_999;
            assert_eq!(
                confirmation(text, &group),
                "この VM のチェックポイント 3 件(45.7 MB 以上)も削除されます。"
            );
            assert_eq!(
                confirmation(
                    text,
                    &SourceCheckpoints {
                        unknown_size: false,
                        ..group
                    }
                ),
                "この VM のチェックポイント 3 件(45.8 MB)も削除されます。"
            );
            let note = delete_consequences(
                text,
                "この VM のチェックポイント 2 件(45.7 MB 以上)も削除されます。",
            );
            assert_eq!(
                note.lines().take(2).collect::<Vec<_>>(),
                [
                    "この VM のディスクの内容はすべて失われ、元に戻せません。",
                    "この VM のチェックポイント 2 件(45.7 MB 以上)も削除されます。"
                ]
            );
            assert_eq!(checkpoint_size(49_999), "49999 B");
            assert_eq!(checkpoint_size(50_000), "0.1 MB");
            assert_eq!(checkpoint_size(1_000_000_000), "1.0 GB");
        });
    }
}
