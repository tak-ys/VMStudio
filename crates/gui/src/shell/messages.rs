use super::{Messages, Shell};
use slint::ComponentHandle;

pub(super) fn templates(
    ui: &Shell,
    error: vmstudio_app::templates::TemplateError,
) -> slint::SharedString {
    use vmstudio_app::templates::TemplateError;
    let messages = ui.global::<Messages>();
    match error {
        TemplateError::DiskRange => messages.invoke_templates_disk_range(),
        TemplateError::InvalidDestinations => messages.invoke_invalid_destinations(),
        TemplateError::InvalidImage => messages.invoke_templates_invalid_image(),
        TemplateError::HostLimits => messages.invoke_templates_host_limits(),
        TemplateError::Read => messages.invoke_templates_read(),
        TemplateError::Write => messages.invoke_templates_write(),
        TemplateError::NameLength => messages.invoke_templates_name_length(),
        TemplateError::DuplicateName => messages.invoke_templates_duplicate_name(),
        TemplateError::Capacity => messages.invoke_templates_capacity(),
        TemplateError::CannotEdit => messages.invoke_templates_cannot_edit(),
        TemplateError::Missing => messages.invoke_templates_missing(),
        TemplateError::Locked => messages.invoke_templates_locked(),
        TemplateError::Changed => messages.invoke_templates_changed(),
    }
}

pub(super) fn checkpoints(
    ui: &Shell,
    error: vmstudio_app::checkpoints::CheckpointError,
) -> slint::SharedString {
    use vmstudio_app::checkpoints::CheckpointError;
    let messages = ui.global::<Messages>();
    match error {
        CheckpointError::Unverified => messages.invoke_checkpoints_unverified(),
        CheckpointError::Catalog => messages.invoke_checkpoints_catalog(),
        CheckpointError::Busy => messages.invoke_checkpoints_busy(),
        CheckpointError::NameLength => messages.invoke_checkpoints_name_length(),
        CheckpointError::LowSpace => messages.invoke_checkpoints_low_space(),
        CheckpointError::VersionMismatch => messages.invoke_checkpoints_version_mismatch(),
        CheckpointError::UnreadableJournal => messages.invoke_checkpoints_unreadable_journal(),
        CheckpointError::SelectionChanged => messages.invoke_checkpoints_selection_changed(),
        CheckpointError::RecordChanged => messages.invoke_checkpoints_record_changed(),
        CheckpointError::DeleteFile => messages.invoke_checkpoints_delete_file(),
        CheckpointError::NoDestination => messages.invoke_checkpoints_no_destination(),
        CheckpointError::Unsupported => messages.invoke_checkpoints_unsupported(),
        CheckpointError::NotRunning => messages.invoke_checkpoints_not_running(),
        CheckpointError::StateChanged => messages.invoke_checkpoints_state_changed(),
        CheckpointError::SaveStart => messages.invoke_checkpoints_save_start(),
        CheckpointError::InvalidVmName => messages.invoke_checkpoints_invalid_vm_name(),
        CheckpointError::NameInUse => messages.invoke_checkpoints_name_in_use(),
        CheckpointError::RestoreStart => messages.invoke_checkpoints_restore_start(),
        CheckpointError::UnknownResult => messages.invoke_checkpoints_unknown_result(),
        CheckpointError::SaveFile => messages.invoke_checkpoints_save_file(),
        CheckpointError::UnknownDestination => messages.invoke_checkpoints_unknown_destination(),
        CheckpointError::UnknownSpace => messages.invoke_checkpoints_unknown_space(),
    }
}

pub(super) fn failure(
    ui: &Shell,
    report: &vmstudio_app::feedback::Failure,
) -> crate::presentation::failure::Failure {
    let messages = ui.global::<Messages>();
    crate::presentation::failure::Failure::for_backend(
        &messages,
        report,
        ui.get_simulation(),
        |e| checkpoints(ui, e).into(),
    )
}
