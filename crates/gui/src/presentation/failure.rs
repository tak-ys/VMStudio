use super::Catalog;
use vmstudio_app::{
    controller::RequestError,
    feedback::{DiskSpace, Failure as Report, FailureKind, OperationFailure},
};
use vmstudio_domain::{
    diagnostic::{CliDiagnostic, Diagnostics, Excerpt},
    ListError, Operation,
};

#[derive(Clone, Copy, Default)]
pub enum Recovery {
    #[default]
    Refresh,
    Settings,
    Dismiss,
}

#[derive(Clone)]
pub struct Failure {
    pub recovery: Recovery,
    pub summary: String,
    pub description: String,
    pub detail: String,
}

fn append_command(
    text: &Catalog<'_>,
    detail: &mut String,
    label: &str,
    diagnostic: &CliDiagnostic,
) {
    if !detail.is_empty() {
        detail.push('\n');
    }
    let code = diagnostic
        .exit_code
        .map(|c| c.to_string())
        .unwrap_or_else(|| text.invoke_unknown().to_string());
    detail.push_str(&text.invoke_exit_code(label.into(), code.into()));
    let redacted = text.invoke_redacted();
    let excerpt = match &diagnostic.stderr {
        Excerpt::MissingLibraries => "libkrun/libkrunfw not found".into(),
        Excerpt::NetworkSocketPathTooLong => "path must be shorter than SUN_LEN".into(),
        Excerpt::Masked => text.invoke_masked_diagnostic().to_string(),
        Excerpt::Phrases(parts) => parts
            .iter()
            .map(|part| part.unwrap_or(&redacted))
            .collect::<Vec<_>>()
            .join(": ")
            .chars()
            .take(200)
            .collect(),
    };
    if !excerpt.is_empty() {
        detail.push('\n');
        detail.push_str(&excerpt);
    }
}

impl Failure {
    fn with_description(
        text: &Catalog<'_>,
        summary: String,
        reason: &str,
        description: String,
        diagnostics: &Diagnostics,
    ) -> Self {
        let mut detail = String::new();
        if description != reason
            || (diagnostics.operation.is_none() && diagnostics.inventory.is_none())
        {
            detail.push_str(reason);
        }
        if let Some(d) = &diagnostics.operation {
            append_command(text, &mut detail, &text.invoke_operation(), d);
        }
        if let Some(d) = &diagnostics.inventory {
            append_command(text, &mut detail, &text.invoke_inventory(), d);
        }
        Self {
            recovery: Recovery::Refresh,
            summary,
            description,
            detail,
        }
    }
}

fn disk_description(text: &Catalog<'_>, reason: &str, available: Option<DiskSpace>) -> String {
    let Some(space) = available.filter(|s| s.bytes < vmstudio_app::checkpoints::MIN_FREE_BYTES)
    else {
        return reason.into();
    };
    // Round down so a value below the threshold never displays as 1.00 GB.
    let disk = space.drive.map_or_else(
        || text.invoke_disk(),
        |letter| text.invoke_drive(letter.to_string().into()),
    );
    let remaining = format!("0.{:02}", space.bytes / 10_000_000);
    text.invoke_disk_full(disk, remaining.into()).to_string()
}

impl Failure {
    pub fn for_backend(
        text: &Catalog<'_>,
        report: &Report,
        simulation: bool,
        checkpoint_reason: impl Fn(vmstudio_app::checkpoints::CheckpointError) -> String,
    ) -> Self {
        use FailureKind::*;
        let (summary, reason): (String, String) = match &report.kind {
            Inventory(error) => (
                text.invoke_list_failure().to_string(),
                match error {
                    ListError::BadJson => text.invoke_list_invalid().to_string(),
                    ListError::MissingCli => text.invoke_list_no_cli().to_string(),
                    ListError::NonzeroExit => text.invoke_list_nonzero().to_string(),
                },
            ),
            Snapshot => (
                text.invoke_list_failure().to_string(),
                text.invoke_snapshot_error().to_string(),
            ),
            Configuration(reason) => (
                if matches!(
                    reason,
                    vmstudio_app::feedback::ConfigurationError::NotConfigured
                ) {
                    text.invoke_config_unregistered().to_string()
                } else {
                    text.invoke_unusable_cli().to_string()
                },
                match reason {
                    vmstudio_app::feedback::ConfigurationError::TerminalOpen => {
                        text.invoke_config_terminal().to_string()
                    }
                    vmstudio_app::feedback::ConfigurationError::Journal => {
                        text.invoke_config_journal().to_string()
                    }
                    vmstudio_app::feedback::ConfigurationError::JournalVersion(v) => {
                        text.invoke_config_owner(v.as_str().into()).to_string()
                    }
                    vmstudio_app::feedback::ConfigurationError::NotConfigured => {
                        text.invoke_config_missing().to_string()
                    }
                    vmstudio_app::feedback::ConfigurationError::InvalidPath => {
                        text.invoke_config_path().to_string()
                    }
                    vmstudio_app::feedback::ConfigurationError::NotFound => {
                        text.invoke_config_not_found().to_string()
                    }
                    vmstudio_app::feedback::ConfigurationError::FoundVersion(version) => text
                        .invoke_config_version_found(version.as_str().into())
                        .to_string(),
                    vmstudio_app::feedback::ConfigurationError::UnsupportedVersion => {
                        text.invoke_config_version().to_string()
                    }
                    vmstudio_app::feedback::ConfigurationError::Launch => {
                        text.invoke_config_start().to_string()
                    }
                    vmstudio_app::feedback::ConfigurationError::Save => {
                        text.invoke_config_save().to_string()
                    }
                },
            ),
            Checkpoint(reason) => (
                text.invoke_checkpoint_failure().to_string(),
                checkpoint_reason(*reason),
            ),
            Terminal {
                state_changed: false,
            } if simulation => (
                text.invoke_terminal_failure().to_string(),
                text.invoke_terminal_sim().to_string(),
            ),
            Terminal { state_changed } => (
                text.invoke_terminal_failure().to_string(),
                if *state_changed {
                    text.invoke_terminal_state().to_string()
                } else {
                    text.invoke_terminal_settings().to_string()
                },
            ),
            Delete(reason) => (
                text.invoke_delete_canceled().to_string(),
                checkpoint_reason(*reason),
            ),
            DeleteRunning => (
                text.invoke_delete_canceled().to_string(),
                text.invoke_delete_running().to_string(),
            ),
            UnreadableJournal => (
                text.invoke_journal_read().to_string(),
                text.invoke_check_disk().to_string(),
            ),
            RemainingCheckpoints(reason) => (
                text.invoke_delete_remainder().to_string(),
                checkpoint_reason(*reason),
            ),
            SaveCheckpoint(reason) => (
                text.invoke_save_checkpoint_failed().to_string(),
                checkpoint_reason(*reason),
            ),
            Operation {
                vm,
                operation,
                reason,
            } => {
                let summary = operation_summary(text, vm.as_deref(), *operation, reason);
                let reason = match reason {
                    OperationFailure::FinalInventory
                    | OperationFailure::Request(RequestError::BackendUnavailable)
                        if *operation == vmstudio_domain::Operation::Create =>
                    {
                        text.invoke_create_unknown().to_string()
                    }
                    OperationFailure::PreflightInventory => {
                        text.invoke_preflight_failed().to_string()
                    }
                    OperationFailure::Request(RequestError::StateChanged) => {
                        text.invoke_state_changed().to_string()
                    }
                    OperationFailure::Request(error @ RequestError::DiskMismatch { .. }) => {
                        disk_mismatch(text, *error)
                    }
                    OperationFailure::Request(RequestError::NetworkMismatch) => {
                        text.invoke_network_mismatch().to_string()
                    }
                    OperationFailure::Request(RequestError::Locked) => {
                        text.invoke_wait_unlocked().to_string()
                    }
                    OperationFailure::Request(RequestError::JournalUnavailable) => {
                        text.invoke_journal_write().to_string()
                    }
                    OperationFailure::Request(RequestError::Unsupported) => {
                        text.invoke_unsupported().to_string()
                    }
                    OperationFailure::Request(RequestError::InvalidInput) => {
                        text.invoke_invalid_input().to_string()
                    }
                    OperationFailure::Request(RequestError::BackendUnavailable)
                        if *operation == vmstudio_domain::Operation::Start =>
                    {
                        match report.diagnostics.operation.as_ref().map(|d| &d.stderr) {
                            Some(Excerpt::MissingLibraries) => {
                                text.invoke_missing_libraries().to_string()
                            }
                            Some(Excerpt::NetworkSocketPathTooLong) => {
                                text.invoke_network_socket_path_too_long().to_string()
                            }
                            _ => text.invoke_backend_unknown().to_string(),
                        }
                    }
                    OperationFailure::Request(RequestError::BackendUnavailable) => {
                        text.invoke_backend_unknown().to_string()
                    }
                    OperationFailure::FinalInventory => text.invoke_final_list().to_string(),
                };
                (summary, reason)
            }
        };
        let mut failure = Self::with_description(
            text,
            summary,
            &reason,
            disk_description(text, &reason, report.available),
            &report.diagnostics,
        );
        failure.recovery = match &report.kind {
            Terminal { .. }
            | Operation {
                reason: OperationFailure::Request(RequestError::DiskMismatch { .. }),
                ..
            } => Recovery::Dismiss,
            Configuration(_) | Inventory(ListError::MissingCli) => Recovery::Settings,
            _ => Recovery::Refresh,
        };
        failure
    }
}
fn operation_summary(
    text: &Catalog<'_>,
    vm: Option<&str>,
    op: Operation,
    reason: &OperationFailure,
) -> String {
    let mismatch = match reason {
        OperationFailure::Request(RequestError::DiskMismatch { storage, overlay }) => {
            Some(*storage == Some(true) || *overlay == Some(true))
        }
        _ => None,
    };
    macro_rules! named {
        ($with:ident, $without:ident) => {
            match vm {
                Some(vm) => text.$with(vm.into()).to_string(),
                None => text.$without().to_string(),
            }
        };
    }
    match (op, mismatch) {
        (_, Some(true)) => named!(
            invoke_verify_partial_size,
            invoke_verify_partial_size_unnamed
        ),
        (_, Some(false)) => named!(invoke_verify_size, invoke_verify_size_unnamed),
        (Operation::Start, _) => named!(invoke_verify_start, invoke_verify_start_unnamed),
        (Operation::GrowDisks, _) => {
            named!(invoke_verify_grow_disks, invoke_verify_grow_disks_unnamed)
        }
        (Operation::SetNetwork, _) => {
            named!(invoke_verify_set_network, invoke_verify_set_network_unnamed)
        }
        (Operation::Branch, _) => named!(invoke_verify_branch, invoke_verify_branch_unnamed),
        (Operation::Stop, _) => named!(invoke_verify_stop, invoke_verify_stop_unnamed),
        (Operation::Create, _) => named!(invoke_verify_create, invoke_verify_create_unnamed),
        (Operation::Delete, _) => named!(invoke_verify_delete, invoke_verify_delete_unnamed),
        (Operation::Checkpoint, _) => {
            named!(invoke_verify_checkpoint, invoke_verify_checkpoint_unnamed)
        }
    }
}

pub(crate) fn disk_mismatch(text: &Catalog<'_>, error: RequestError) -> String {
    match error {
        RequestError::DiskMismatch {
            storage: Some(false),
            overlay: Some(true),
        } => text.invoke_only_system_grew().to_string(),
        RequestError::DiskMismatch {
            storage: Some(true),
            overlay: Some(false),
        } => text.invoke_only_disk_grew().to_string(),
        RequestError::DiskMismatch {
            storage: Some(false),
            overlay: Some(false),
        } => text.invoke_neither_grew().to_string(),
        RequestError::DiskMismatch {
            storage: Some(false),
            ..
        } => text.invoke_disk_size_mismatch().to_string(),
        _ => text.invoke_system_size_mismatch().to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_an_unconfigured_cli_gets_the_first_run_instructions() {
        use vmstudio_app::feedback::{ConfigurationError as Config, Feedback};
        crate::presentation::with_japanese_text(|text| {
            let render = |error| {
                let report = Feedback(|| None).message(FailureKind::Configuration(error));
                Failure::for_backend(text, &report, false, |_| unreachable!())
            };
            let check = |title: &str, action: &str, unavailable: &str| {
                let first = render(Config::NotConfigured);
                assert_eq!(first.summary, title);
                assert_eq!(first.description, action);
                assert!(matches!(first.recovery, Recovery::Settings));
                for error in [
                    Config::NotFound,
                    Config::Launch,
                    Config::UnsupportedVersion,
                    Config::InvalidPath,
                ] {
                    let failure = render(error);
                    assert_eq!(failure.summary, unavailable);
                    assert_ne!(failure.description, action);
                }
            };
            check("smolvm が登録されていません。", "設定の「参照…」で smolvm.exe を選び、「設定を適用」を押してください。ダウンロード先は「実行ファイル」の ? に表示されます。", "smolvm を利用できません。");
            #[cfg(windows)]
            {
                slint::select_bundled_translation("").unwrap();
                check("smolvm isn’t registered.", "In Settings, click Browse… to choose smolvm.exe, then click Apply settings. The ? next to Executable shows the download URL.", "smolvm is unavailable.");
                slint::select_bundled_translation("ja").unwrap();
            }
        });
    }

    #[test]
    fn network_socket_path_matches_only_the_recorded_diagnostic() {
        // Complete stderr from the isolated Windows 1.46.5 distribution with a 70-byte state directory.
        let stderr = r#"Starting machine 'vmstudio-e147'...
Error: agent operation failed: start machine: agent operation failed: monitor agent: Error: agent operation failed: configure virtio-net: failed to bind virtio-net socket: path must be shorter than SUN_LEN (boot process exited (code 1) before the agent was ready)"#;
        let diagnostic = vmstudio_backend_smolvm::diagnostic;
        for other in [
            format!("extra {stderr}"),
            format!("{stderr} extra"),
            format!("{stderr}\nextra"),
            stderr.replace("SUN_LEN", "secret"),
            stderr.replace("vmstudio-e147", "invalid/name"),
        ] {
            assert_eq!(
                diagnostic(Some(1), other.as_bytes()).stderr,
                Excerpt::Masked
            );
        }
        assert_eq!(
            diagnostic(Some(2), stderr.as_bytes()).stderr,
            Excerpt::Masked
        );
        let report = vmstudio_app::feedback::Feedback(|| None)
            .operation(
                &vmstudio_backend_smolvm::codec::CODEC,
                "vmstudio-e147",
                Operation::Start,
                &Err(RequestError::BackendUnavailable),
                Diagnostics {
                    operation: Some(diagnostic(Some(1), stderr.as_bytes())),
                    inventory: None,
                },
            )
            .unwrap();
        crate::presentation::with_japanese_text(|text| {
            let check = |hint: &str| {
                let failure = Failure::for_backend(text, &report, false, |_| unreachable!());
                assert_eq!(failure.description, hint);
                assert!(failure
                    .detail
                    .ends_with("path must be shorter than SUN_LEN"));
                assert!(!failure.detail.contains("vmstudio-e147"));
            };
            check("smolvm が通信に使うファイルのパスが長すぎるため、VM を起動できません。");
            #[cfg(windows)]
            {
                slint::select_bundled_translation("").unwrap();
                check("smolvm can’t start this VM because the path to its network socket is too long.");
                slint::select_bundled_translation("ja").unwrap();
            }
        });
    }

    #[test]
    fn start_missing_libraries_matches_only_the_recorded_diagnostic() {
        // Complete stderr from the isolated Windows 1.46.5 distribution without DLLs.
        let stderr = r#"Starting machine 'vmstudio-dll-4c44f384'...
Error: agent operation failed: start machine: agent operation failed: monitor agent: Error: agent operation failed: find libraries: libkrun/libkrunfw not found. Install smolvm with bundled libraries or set SMOLVM_LIB_DIR. (boot process exited (code 1) before the agent was ready)"#;
        let diagnostic = vmstudio_backend_smolvm::diagnostic;
        for other in [
            format!("extra {stderr}"),
            format!("{stderr} extra"),
            format!("{stderr}\nextra"),
            stderr.replace("not found", "unavailable"),
        ] {
            assert_eq!(
                diagnostic(Some(1), other.as_bytes()).stderr,
                Excerpt::Masked
            );
        }
        assert_eq!(
            diagnostic(Some(2), stderr.as_bytes()).stderr,
            Excerpt::Masked
        );
        let report = vmstudio_app::feedback::Feedback(|| None)
            .operation(
                &vmstudio_backend_smolvm::codec::CODEC,
                "vmstudio-dll-4c44f384",
                Operation::Start,
                &Err(RequestError::BackendUnavailable),
                Diagnostics {
                    operation: Some(diagnostic(Some(1), stderr.as_bytes())),
                    inventory: None,
                },
            )
            .unwrap();
        crate::presentation::with_japanese_text(|text| {
            let check = |hint: &str| {
                let failure = Failure::for_backend(text, &report, false, |_| unreachable!());
                assert_eq!(failure.description, hint);
                assert!(failure.detail.ends_with("libkrun/libkrunfw not found"));
                assert!(!failure.detail.contains("vmstudio-dll"));
            };
            check("smolvm のファイルが不足しています。公式の ZIP に入っていたファイルがすべて同じフォルダーにあることを確認してください。");
            #[cfg(windows)]
            {
                slint::select_bundled_translation("").unwrap();
                check("Some smolvm files are missing. Check that all files from its ZIP are in the same folder.");
                slint::select_bundled_translation("ja").unwrap();
            }
        });
    }

    #[test]
    fn network_mismatch_preserves_the_cli_hint_but_not_the_rejected_host() {
        // Windows 1.35.4 and 1.46.5 return the same stderr for this update.
        let stderr = br#"Error: config operation failed: allow host pattern: invalid host pattern "bad name": use an exact DNS hostname or *.domain"#;
        let report = vmstudio_app::feedback::Feedback(|| None)
            .operation(
                &vmstudio_backend_smolvm::codec::CODEC,
                "vmstudio-ui6",
                Operation::SetNetwork,
                &Err(RequestError::NetworkMismatch),
                Diagnostics {
                    operation: Some(vmstudio_backend_smolvm::diagnostic(Some(1), stderr)),
                    inventory: None,
                },
            )
            .unwrap();
        crate::presentation::with_japanese_text(|text| {
            let check = |code: &str, masked: &str| {
                let failure = Failure::for_backend(text, &report, false, |_| unreachable!());
                assert_eq!(
                    failure.description,
                    text.invoke_network_mismatch().to_string()
                );
                assert!(failure.detail.contains(code));
                assert!(failure.detail.contains(masked));
                assert!(failure
                    .detail
                    .ends_with("use an exact DNS hostname or *.domain"));
                assert!(!failure.detail.contains("bad name"));
            };
            check("操作の終了コード: 1", "［伏字］");
            #[cfg(windows)]
            {
                slint::select_bundled_translation("").unwrap();
                check("Operation exit code: 1", "[redacted]");
                slint::select_bundled_translation("ja").unwrap();
            }
        });
    }

    #[test]
    fn failed_start_names_the_vm_and_explains_the_changed_state() {
        crate::presentation::with_japanese_text(|text| {
            let reason = RequestError::StateChanged;
            let report = vmstudio_app::feedback::Feedback(|| None)
                .operation(
                    &vmstudio_backend_smolvm::codec::CODEC,
                    "vmstudio-start",
                    Operation::Start,
                    &Err(reason),
                    Diagnostics::default(),
                )
                .unwrap();
            let failure = Failure::for_backend(text, &report, false, |_| unreachable!());
            assert_eq!(
                failure.summary,
                "VM「vmstudio-start」の起動を確認できませんでした。"
            );
            assert!(failure
                .description
                .contains("VM の状態が変わったため、操作を中止しました。"));
            assert_eq!(failure.description, failure.detail);
        });
    }

    #[test]
    fn low_space_preserves_original_reason_before_command_details() {
        crate::presentation::with_japanese_text(|text| {
            let reason = "一覧を取得できませんでした。";
            let diagnostics = Diagnostics {
                inventory: Some(vmstudio_backend_smolvm::diagnostic(
                    Some(19),
                    b"ErRoR: token=example",
                )),
                operation: None,
            };
            let failure = Failure::with_description(
                text,
                "失敗".into(),
                reason,
                disk_description(
                    text,
                    reason,
                    Some(DiskSpace {
                        bytes: 160_000_000,
                        drive: None,
                    }),
                ),
                &diagnostics,
            );
            assert!(failure.description.contains("0.16 GB"));
            let mut lines = failure.detail.lines();
            assert_eq!(lines.next(), Some(reason));
            assert_eq!(lines.next(), Some("一覧取得の終了コード: 19"));
            assert!(lines.next().unwrap().contains("表示しません"));
            assert!(!failure.detail.contains("token="));
        });
    }

    #[test]
    fn low_space_is_reported_only_below_one_decimal_gb() {
        crate::presentation::with_japanese_text(|text| {
            assert!(disk_description(
                text,
                "原因",
                Some(DiskSpace {
                    bytes: 169_999_999,
                    drive: None
                })
            )
            .contains("0.16 GB"));
            assert_eq!(
                disk_description(
                    text,
                    "原因",
                    Some(DiskSpace {
                        bytes: 1_000_000_000,
                        drive: None
                    })
                ),
                "原因"
            );
            assert!(disk_description(
                text,
                "原因",
                Some(DiskSpace {
                    bytes: 160_000_000,
                    drive: Some('D')
                })
            )
            .starts_with("D: ドライブの空き容量"));
            assert_eq!(disk_description(text, "原因", None), "原因");
        });
    }
}
