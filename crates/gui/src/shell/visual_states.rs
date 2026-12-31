//! Manual visual fixtures. Set VMSTUDIO_SCREEN_DIR to an empty directory
//! and run this ignored test with the offscreen software renderer.
use super::*;
use slint::Model;
use std::{fs::File, io::Write, path::Path};
use vmstudio_domain::validation::HostLimits;

fn capture(window: &impl ComponentHandle, out: &Path, name: &str) {
    capture_at_size(window, out, name, (960., 600.));
    if let Some(compact) = std::env::var_os("VMSTUDIO_SCREEN_MIN_DIR") {
        let base = std::env::var_os("VMSTUDIO_SCREEN_DIR").unwrap();
        let destination = Path::new(&compact).join(out.strip_prefix(&base).unwrap());
        std::fs::create_dir_all(&destination).unwrap();
        capture_at_size(window, &destination, name, (730., 480.));
        window
            .window()
            .set_size(slint::LogicalSize::new(960., 600.));
    }
}

pub(super) fn capture_at_size(
    window: &impl ComponentHandle,
    out: &Path,
    name: &str,
    size: (f32, f32),
) {
    window.show().unwrap();
    window
        .window()
        .set_size(slint::LogicalSize::new(size.0, size.1));
    slint::platform::update_timers_and_animations();
    i_slint_backend_testing::testing_backend::mock_elapsed_time(220);
    slint::platform::update_timers_and_animations();
    save_snapshot(window, out, name);
}

fn save_snapshot(window: &impl ComponentHandle, out: &Path, name: &str) {
    let pixels = window.window().take_snapshot().unwrap();
    let mut file = File::create_new(out.join(format!("{name}.ppm"))).unwrap();
    writeln!(file, "P6\n{} {}\n255", pixels.width(), pixels.height()).unwrap();
    let rgb: Vec<u8> = pixels
        .as_slice()
        .iter()
        .flat_map(|p| [p.r, p.g, p.b])
        .collect();
    file.write_all(&rgb).unwrap();
    window.hide().unwrap();
}

fn model<T: Clone + 'static>(rows: Vec<T>) -> ModelRc<T> {
    ModelRc::new(VecModel::from(rows))
}

fn running(ui: &Shell, name: &str) -> RowInfo {
    RowInfo {
        name: name.into(),
        storage: disks::field(
            &ui.global::<Messages>(),
            vmstudio_domain::DiskLimit::VersionDefault(20),
        ),
        overlay: disks::field(
            &ui.global::<Messages>(),
            vmstudio_domain::DiskLimit::VersionDefault(10),
        ),
        grow_block: ui.global::<Messages>().invoke_grow_stopped(),
        status: ui.global::<Messages>().invoke_status_running(),
        cpu: "2 vCPU".into(),
        memory: "768 MiB".into(),
        running: true,
        stop: true,
        network_plain: true,
        network_known: true,
        tone: StatusTone::Running,
        ..Default::default()
    }
}

fn saved(text: &Messages, i: usize) -> CheckpointRow {
    CheckpointRow {
        id: format!("{i:032x}").into(),
        name: format!("作業前 {i}").into(),
        source: "vmstudio-demo".into(),
        origin: text.invoke_source_vm("vmstudio-demo".into()),
        version: "1.35.4".into(),
        local_summary: "2026/11/28 19:44　45.7 MB".into(),
        restore: true,
        rename: true,
        remove: true,
        ..Default::default()
    }
}

pub(crate) fn offscreen_shell() -> Shell {
    use i_slint_backend_testing::{TestingBackend, TestingBackendOptions};
    slint::platform::set_platform(Box::new(TestingBackend::new(TestingBackendOptions {
        mock_time: true,
        threading: false,
        renderer_name: Some("software".into()),
    })))
    .unwrap();
    let ui = Shell::new().unwrap();
    let (tx, _) = crate::worker::channel();
    super::egress::install(&ui, &tx);
    crate::language::select();
    apply_capabilities(&ui, vmstudio_backend_smolvm::codec::CAPABILITIES);
    set_image_choices(&ui, &[], "");
    ui
}

#[test]
fn bundled_catalog_preserves_names_and_translates_counts() {
    let ui = offscreen_shell();
    let text = ui.global::<Messages>();
    let name: slint::SharedString = "個人の VM".into();
    slint::select_bundled_translation("").unwrap();
    assert_eq!(text.invoke_vm_created(name.clone()), "Created 個人の VM.");
    assert_eq!(text.invoke_status_unknown(), "Unknown state");
    assert_eq!(
        crate::presentation::confirmation(
            &text,
            &vmstudio_app::checkpoints::SourceCheckpoints {
                ids: ["a", "b"].into_iter().map(String::from).collect(),
                known_bytes: 45_700_000,
                unknown_size: true,
                ..Default::default()
            }
        ),
        "2 checkpoints (at least 45.7 MB) for this VM will also be deleted."
    );
    for (count, expected) in [
        (0, "0 checkpoints"),
        (1, "1 checkpoint"),
        (2, "2 checkpoints"),
    ] {
        assert_eq!(
            text.invoke_deleting_checkpoints(count, "4 MB".into())
                .as_str(),
            format!("{expected} (4 MB) for this VM will also be deleted.")
        );
    }
    slint::select_bundled_translation("ja").unwrap();
    assert_eq!(
        text.invoke_vm_created(name),
        "「個人の VM」を作成しました。"
    );
    let diagnostic =
        vmstudio_backend_smolvm::diagnostic(Some(1), "permission denied: ".repeat(50).as_bytes());
    let report = vmstudio_app::feedback::Feedback(|| None)
        .inventory(
            Some(Err(vmstudio_domain::ListError::NonzeroExit)),
            vmstudio_domain::diagnostic::Diagnostics {
                inventory: Some(diagnostic),
                operation: None,
            },
        )
        .unwrap();
    assert_eq!(
        messages::failure(&ui, &report)
            .detail
            .lines()
            .last()
            .unwrap()
            .chars()
            .count(),
        200
    );
    for count in 0..=2 {
        assert_eq!(
            text.invoke_deleting_checkpoints(count, "4 MB".into())
                .as_str(),
            format!("この VM のチェックポイント {count} 件(4 MB)も削除されます。")
        );
    }
}

#[test]
fn branch_menu_follows_the_selected_simulator_capability() {
    use slint::platform::{PointerEventButton, WindowEvent};
    use std::{cell::Cell, rc::Rc};
    use vmstudio_domain::backend::Backend;

    let ui = offscreen_shell();
    let mut sim = vmstudio_backend_sim::Simulator::default();
    ui.set_info(model(vec![RowInfo {
        branchable: true,
        ..running(&ui, "vmstudio-example")
    }]));
    let selected = Rc::new(Cell::new(""));
    let result = selected.clone();
    ui.on_ask_branch(move |_| result.set("branch"));
    let result = selected.clone();
    ui.global::<VmActions>()
        .on_open_terminal(move |_| result.set("terminal"));
    ui.show().unwrap();
    ui.window().set_size(slint::LogicalSize::new(960., 600.));
    let click = |y| {
        ui.set_menu_index(0);
        ui.window().take_snapshot().unwrap();
        let position = slint::LogicalPosition::new(60., y);
        let button = PointerEventButton::Left;
        ui.window()
            .dispatch_event(WindowEvent::PointerPressed { position, button });
        ui.window()
            .dispatch_event(WindowEvent::PointerReleased { position, button });
    };
    apply_capabilities(&ui, sim.capabilities());
    let branch_y = (64..200)
        .step_by(8)
        .find(|&y| {
            click(y as f32);
            selected.get() == "branch"
        })
        .expect("running VM offers branch");
    let mut caps = sim.capabilities();
    caps.branch = false;
    sim.capability_override = Some(caps);
    apply_capabilities(&ui, sim.capabilities());
    selected.set("");
    click(branch_y as f32);
    assert_eq!(
        selected.get(),
        "terminal",
        "next item occupies the removed branch row"
    );
}

#[test]
fn journal_failure_keeps_its_recovery_action_until_the_journal_is_readable() {
    use slint::platform::{PointerEventButton, WindowEvent};
    use std::{cell::Cell, rc::Rc};

    let ui = offscreen_shell();
    let requested = Rc::new(Cell::new(""));
    let action = requested.clone();
    ui.on_ask_reset(move || action.set("reset"));
    let action = requested.clone();
    ui.on_refresh(move || action.set("refresh"));
    ui.set_failure_heading("一覧を取得できませんでした。".into());
    ui.set_failure_description("一覧の取得を再試行してください。".into());
    ui.set_banner_action(BannerAction::Refresh);
    ui.set_journal_unreadable(true);
    ui.set_can_reset(true);
    ui.set_message("操作記録を確認してください。".into());
    ui.show().unwrap();
    ui.window().set_size(slint::LogicalSize::new(960., 600.));
    let click = |x, y| {
        ui.window().take_snapshot().unwrap();
        let position = slint::LogicalPosition::new(x, y);
        let button = PointerEventButton::Left;
        ui.window()
            .dispatch_event(WindowEvent::PointerPressed { position, button });
        ui.window()
            .dispatch_event(WindowEvent::PointerReleased { position, button });
    };
    click(400., 78.);
    assert_eq!(
        requested.get(),
        "reset",
        "the journal banner should offer recovery"
    );

    ui.set_journal_unreadable(false);
    ui.set_can_reset(false);
    ui.set_message("".into());
    click(862., 42.);
    assert_eq!(
        requested.get(),
        "refresh",
        "the remaining list failure should offer retry"
    );
}

#[test]
fn grow_mismatch_is_dismissible_and_unreadable_result_refreshes_only() {
    use slint::platform::{PointerEventButton, WindowEvent};
    use std::{cell::Cell, rc::Rc};
    let ui = offscreen_shell();
    let refreshes = Rc::new(Cell::new(0));
    let observed = refreshes.clone();
    ui.on_refresh(move || observed.set(observed.get() + 1));
    ui.on_ask_grow(|_| panic!("A result banner must not reopen or dispatch a grow operation"));
    for (error, title, action) in [
        (
            RequestError::DiskMismatch {
                storage: Some(true),
                overlay: Some(false),
            },
            "容量の一部を変更できませんでした。",
            BannerAction::Dismiss,
        ),
        (
            RequestError::DiskMismatch {
                storage: None,
                overlay: Some(false),
            },
            "容量を変更できませんでした。",
            BannerAction::Dismiss,
        ),
        (
            RequestError::BackendUnavailable,
            "容量の変更を確認できませんでした。",
            BannerAction::Refresh,
        ),
    ] {
        let report = vmstudio_app::feedback::Feedback(|| None)
            .operation(
                &vmstudio_backend_smolvm::codec::CODEC,
                "vmstudio-grow",
                vmstudio_domain::Operation::GrowDisks,
                &Err(error),
                Default::default(),
            )
            .unwrap();
        render(
            &ui,
            &View {
                failure: Some(report),
                inventory: Some(Ok(false)),
                ..Default::default()
            },
            "",
        );
        assert_eq!(
            ui.get_failure_heading(),
            format!("VM「vmstudio-grow」の{title}").as_str()
        );
        assert_eq!(ui.get_banner_action(), action);
    }
    ui.show().unwrap();
    ui.window().set_size(slint::LogicalSize::new(960., 600.));
    ui.window().take_snapshot().unwrap();
    let position = slint::LogicalPosition::new(841., 42.);
    let button = PointerEventButton::Left;
    ui.window()
        .dispatch_event(WindowEvent::PointerPressed { position, button });
    ui.window()
        .dispatch_event(WindowEvent::PointerReleased { position, button });
    assert_eq!(refreshes.get(), 1);
}

#[test]
fn success_notice_uses_five_seconds_and_respects_priority_and_navigation() {
    let ui = offscreen_shell();
    install_notice_timer(&ui);
    ui.show().unwrap();
    let tick = |ms| {
        slint::platform::update_timers_and_animations();
        i_slint_backend_testing::testing_backend::mock_elapsed_time(ms);
        slint::platform::update_timers_and_animations();
        ui.window().take_snapshot().unwrap();
        slint::platform::update_timers_and_animations();
    };
    ui.invoke_show_success("最初".into());
    tick(4999);
    assert_eq!(ui.get_success_message(), "最初");
    ui.invoke_show_success("次の通知".into());
    tick(4999);
    assert_eq!(ui.get_success_message(), "次の通知");
    tick(1);
    assert_eq!(ui.get_success_message(), "");
    ui.invoke_show_success("ポイント中".into());
    tick(0);
    // The notice spans the detail header to the right of the 306 px navigation area.
    ui.window()
        .dispatch_event(slint::platform::WindowEvent::PointerMoved {
            position: slint::LogicalPosition::new(410., 14.),
        });
    tick(5000);
    assert_eq!(ui.get_success_message(), "ポイント中");
    ui.window()
        .dispatch_event(slint::platform::WindowEvent::PointerExited);
    tick(1);
    assert_eq!(ui.get_success_message(), "");
    ui.invoke_show_created("作成完了".into());
    tick(4999);
    assert_eq!(ui.get_success_message(), "作成完了");
    tick(1);
    assert_eq!(ui.get_success_message(), "");
    ui.invoke_show_success("保存".into());
    ui.global::<VmActions>().invoke_user_action();
    assert_eq!(ui.get_success_message(), "");
    ui.invoke_show_success("作成".into());
    ui.set_page(Page::Settings);
    tick(1);
    assert_eq!(ui.get_success_message(), "");
    ui.set_log_warning("ログ警告".into());
    ui.invoke_show_success("成功".into());
    tick(6000);
    assert_eq!(ui.get_success_message(), "");
    assert_eq!(ui.get_log_warning(), "ログ警告");
    ui.set_failure_heading("エラー".into());
    ui.invoke_show_success("成功".into());
    tick(6000);
    assert_eq!(ui.get_success_message(), "");
    assert_eq!(ui.get_failure_heading(), "エラー");
}

#[test]
fn disabled_create_button_explains_recovery_on_hover() {
    use slint::platform::WindowEvent;
    let ui = offscreen_shell();
    ui.set_list_readiness(ListReadiness::Failed);
    ui.set_journal_unreadable(true);
    ui.show().unwrap();
    ui.window().set_size(slint::LogicalSize::new(960., 600.));
    ui.window().take_snapshot().unwrap();
    // Centre of the sidebar add button in the 960 x 600 reference layout.
    ui.window().dispatch_event(WindowEvent::PointerMoved {
        position: slint::LogicalPosition::new(251., 20.),
    });
    slint::platform::update_timers_and_animations();
    assert_eq!(
        ui.global::<HelpTip>().get_message(),
        "操作記録の警告を確認してください。"
    );
}

#[test]
fn unknown_image_explains_missing_list_metadata_only_for_that_vm() {
    use slint::platform::WindowEvent;
    let ui = offscreen_shell();
    ui.set_info(model(vec![running(&ui, "vmstudio-unknown")]));
    ui.set_list_readiness(ListReadiness::Ready);
    ui.show().unwrap();
    ui.window().set_size(slint::LogicalSize::new(960., 600.));
    ui.window().take_snapshot().unwrap();
    let tip = ui.global::<HelpTip>();
    let expected = "smolvm の一覧にイメージの情報がありません。内蔵のイメージで作成した VM では、この表示になります。";
    let mut hit = None;
    for y in (100..400).step_by(4) {
        let position = slint::LogicalPosition::new(750., y as f32);
        ui.window()
            .dispatch_event(WindowEvent::PointerMoved { position });
        slint::platform::update_timers_and_animations();
        if tip.get_message() == expected {
            hit = Some(position);
            break;
        }
    }
    let position = hit.expect("hovering the unknown image should explain its source");
    ui.window().dispatch_event(WindowEvent::PointerExited);
    tip.invoke_dismiss();
    ui.set_info(model(vec![RowInfo {
        image: "alpine:3.20".into(),
        ..running(&ui, "vmstudio-known")
    }]));
    ui.window().take_snapshot().unwrap();
    ui.window()
        .dispatch_event(WindowEvent::PointerMoved { position });
    slint::platform::update_timers_and_animations();
    assert!(tip.get_message().is_empty());
}

#[derive(PartialEq)]
enum TipInput {
    Scroll,
    ScrollAndClick,
    SwitchTab,
}

fn network_tip_after_input(input: TipInput) {
    use slint::platform::{Key, PointerEventButton, WindowEvent};
    let ui = offscreen_shell();
    slint::select_bundled_translation("").unwrap();
    ui.set_list_readiness(ListReadiness::Ready);
    ui.set_info(model(vec![RowInfo {
        network_configured: true,
        network_plain: false,
        network_snapshot: "{}".into(),
        ..running(&ui, "vmstudio-demo")
    }]));
    ui.set_selected(0);
    ui.show().unwrap();
    ui.window().set_size(slint::LogicalSize::new(730., 480.));
    let settle = || {
        slint::platform::update_timers_and_animations();
        i_slint_backend_testing::testing_backend::mock_elapsed_time(360);
        slint::platform::update_timers_and_animations();
        ui.window().take_snapshot().unwrap();
    };
    let center = |label: &str| {
        let item = i_slint_backend_testing::ElementHandle::find_by_accessible_label(&ui, label)
            .find(|item| item.size().width > 0.)
            .unwrap();
        let pos = item.absolute_position();
        let size = item.size();
        slint::LogicalPosition::new(pos.x + size.width / 2., pos.y + size.height / 2.)
    };
    let press = |key: Key| {
        let text: slint::SharedString = key.into();
        ui.window()
            .dispatch_event(WindowEvent::KeyPressed { text: text.clone() });
        ui.window()
            .dispatch_event(WindowEvent::KeyReleased { text });
        settle();
    };
    settle();
    let click = |position| {
        let button = PointerEventButton::Left;
        ui.window()
            .dispatch_event(WindowEvent::PointerMoved { position });
        ui.window()
            .dispatch_event(WindowEvent::PointerPressed { position, button });
        ui.window()
            .dispatch_event(WindowEvent::PointerReleased { position, button });
        settle();
    };
    if input == TipInput::SwitchTab {
        click(center("Overview"));
        press(Key::Tab);
    }
    let position = center("About network access");
    let help = ui.global::<HelpTip>();
    ui.window()
        .dispatch_event(WindowEvent::PointerMoved { position });
    settle();
    assert_eq!(help.get_message(), help.get_network_text());
    if input != TipInput::SwitchTab {
        ui.window().dispatch_event(WindowEvent::PointerScrolled {
            position,
            delta_x: 0.,
            delta_y: if input == TipInput::ScrollAndClick {
                -4.
            } else {
                -150.
            },
        });
        settle();
        let moved = center("About network access");
        assert!(moved.y < position.y);
        if input == TipInput::ScrollAndClick {
            assert!(position.y - moved.y < help.get_anchor_height() / 2.);
            assert_eq!(help.get_message(), help.get_network_text());
            click(position);
            assert_eq!(help.get_origin().1, moved.y - help.get_anchor_height() / 2.);
            // Move keyboard focus off the button without opening a different tip.
            click(center("Overview"));
        }
    } else {
        press(Key::Return);
        assert_eq!(ui.get_detail_tab(), DetailTab::Checkpoints);
    }
    ui.window().dispatch_event(WindowEvent::PointerMoved {
        position: slint::LogicalPosition::new(30., 200.),
    });
    settle();
    settle();
    assert!(
        help.get_message().is_empty(),
        "stale tooltip: {}",
        help.get_message()
    );
}

#[test]
fn network_tip_closes_after_wheel_and_pointer_exit() {
    network_tip_after_input(TipInput::Scroll);
}

#[test]
fn network_tip_closes_after_small_scroll_click_and_focus_loss() {
    network_tip_after_input(TipInput::ScrollAndClick);
}

#[test]
fn network_tip_closes_after_keyboard_tab_switch() {
    network_tip_after_input(TipInput::SwitchTab);
}

#[test]
fn checkpoint_help_stays_under_pointer_and_escape_dismisses() {
    use slint::platform::{Key, WindowEvent};
    let ui = offscreen_shell();
    ui.set_info(model(vec![running(&ui, "vmstudio-demo")]));
    ui.set_list_readiness(ListReadiness::Ready);
    ui.show().unwrap();
    ui.window().set_size(slint::LogicalSize::new(960., 600.));
    slint::platform::update_timers_and_animations();
    ui.window().take_snapshot().unwrap();
    let help = ui.global::<HelpTip>();
    let point = |x, y| {
        ui.window().dispatch_event(WindowEvent::PointerMoved {
            position: slint::LogicalPosition::new(x, y),
        });
        slint::platform::update_timers_and_animations();
    };
    // Locate the tab's help target using pointer input on its 30 px strip.
    'scan: for y in (54..80).step_by(4) {
        for x in (450..590).step_by(4) {
            point(x as f32, y as f32);
            if help.get_message().starts_with("VM の現在の状態") {
                break 'scan;
            }
        }
    }
    assert!(help.get_message().starts_with("VM の現在の状態"));
    ui.window().take_snapshot().unwrap();
    let origin = help.get_origin();
    point(origin.0 + 8., origin.1 + help.get_anchor_height() + 8.);
    i_slint_backend_testing::testing_backend::mock_elapsed_time(1000);
    slint::platform::update_timers_and_animations();
    assert!(help.get_message().starts_with("VM の現在の状態"));
    ui.invoke_focus_list();
    let text: slint::SharedString = Key::Escape.into();
    ui.window()
        .dispatch_event(WindowEvent::KeyPressed { text: text.clone() });
    ui.window()
        .dispatch_event(WindowEvent::KeyReleased { text });
    slint::platform::update_timers_and_animations();
    assert!(help.get_message().is_empty());
}

#[test]
#[ignore = "writes the screen matrix to an explicitly supplied empty directory"]
fn capture_screen_matrix() {
    let dir = std::env::var_os("VMSTUDIO_SCREEN_DIR").expect("set an empty screenshot directory");
    let dir = Path::new(&dir);
    assert!(dir.read_dir().unwrap().next().is_none());
    let ui = offscreen_shell();
    let text = ui.global::<Messages>();
    // These injected diagnostics describe test failures; they are not emitted by the product.
    let fixture = |ja: &str, en: &str| -> slint::SharedString {
        if text.invoke_status_running() == "Running" {
            en.into()
        } else {
            ja.into()
        }
    };
    super::typography::install(&ui);
    ui.set_simulation(true);
    ui.set_list_readiness(ListReadiness::Ready);
    let (tx, _rx) = crate::worker::channel();
    create_pane::install(
        &ui,
        &tx,
        HostLimits {
            logical_cpus: 4,
            physical_memory_mib: 8192,
        },
    );
    // Fixed free space makes the reference frames independent of the host volume.
    let weak = ui.as_weak();
    ui.on_space_warning(move |data, system| {
        let ui = weak.upgrade().unwrap();
        create_pane::space_warning(&ui.global::<Messages>(), &data, &system, Some(64 << 30)).into()
    });
    let name = "vmstudio-demo";
    let long = format!("vmstudio-{}", "long-name-".repeat(11).trim_end_matches('-'));
    let snap = |case: &str| capture(&ui, dir, case);
    ui.set_info(model(vec![RowInfo {
        image: "alpine:3.20".into(),
        ..running(&ui, name)
    }]));
    snap("main-normal");
    ui.set_info(model(vec![]));
    snap("main-empty");
    ui.set_message("".into());
    ui.set_info(model(vec![RowInfo {
        status: text.invoke_status_starting(),
        tone: StatusTone::Busy,
        running: false,
        stop: false,
        ..running(&ui, name)
    }]));
    snap("main-busy");
    ui.set_failure_heading(text.invoke_list_failure());
    ui.set_failure_detail(text.invoke_exit_code(text.invoke_inventory(), "19".into()));
    ui.set_failure_description(text.invoke_list_nonzero());
    ui.set_info(model(vec![]));
    ui.set_list_readiness(ListReadiness::Failed);
    snap("main-error");
    ui.set_failure_description(text.invoke_disk_full(text.invoke_drive("D".into()), "0.16".into()));
    snap("main-low-disk");
    ui.set_failure_heading("".into());
    ui.set_failure_detail("".into());
    ui.set_list_readiness(ListReadiness::Ready);
    let mut rows: Vec<_> = (1..=50)
        .map(|i| running(&ui, &format!("vmstudio-{i:02}")))
        .collect();
    rows[0] = running(&ui, &long);
    ui.set_info(model(rows));
    snap("main-many");

    ui.set_info(model(vec![running(&ui, name)]));
    ui.set_page(Page::CreateBlank);
    let draft = Draft {
        name: "vmstudio-build".into(),
        storage: "20".into(),
        overlay: "10".into(),
        cpu: "1".into(),
        memory: "512".into(),
        ..Default::default()
    };
    ui.set_draft(draft.clone());
    let templates = |n: usize| {
        model(
            (1..=n)
                .map(|i| TemplateRow {
                    label: format!("テンプレート {i}").into(),
                    usable: true,
                    ..Default::default()
                })
                .collect(),
        )
    };
    ui.set_templates(templates(2));
    snap("create-normal");
    let weak = ui.as_weak();
    ui.on_space_warning(move |data, system| {
        let ui = weak.upgrade().unwrap();
        create_pane::space_warning(
            &ui.global::<Messages>(),
            &data,
            &system,
            Some(7_500_000_000),
        )
        .into()
    });
    ui.set_draft(Draft {
        storage: "19".into(),
        ..draft.clone()
    });
    snap("create-storage-warning");
    let weak = ui.as_weak();
    ui.on_space_warning(move |data, system| {
        let ui = weak.upgrade().unwrap();
        create_pane::space_warning(&ui.global::<Messages>(), &data, &system, Some(64 << 30)).into()
    });
    ui.set_draft(draft.clone());
    ui.set_picker_open(false);
    ui.set_templates(templates(0));
    snap("create-empty");
    ui.set_pending(true);
    snap("create-busy");
    ui.set_pending(false);
    ui.set_draft(Draft {
        name: "invalid name".into(),
        cpu: "0".into(),
        ..draft.clone()
    });
    ui.set_edited_fields(EditedFields {
        name: true,
        cpu: true,
        ..Default::default()
    });
    snap("create-error");
    ui.set_draft(draft);
    ui.set_templates(templates(50));
    ui.show().unwrap();
    slint::platform::update_timers_and_animations();
    ui.window().take_snapshot().unwrap();
    let position = slint::LogicalPosition::new(460., 30.);
    let button = slint::platform::PointerEventButton::Left;
    ui.window()
        .dispatch_event(slint::platform::WindowEvent::PointerPressed { position, button });
    ui.window()
        .dispatch_event(slint::platform::WindowEvent::PointerReleased { position, button });
    assert!(
        ui.get_picker_open(),
        "template selector opens at the create heading"
    );
    snap("create-many");
    ui.show().unwrap();
    let key = |key: slint::platform::Key| {
        let text: slint::SharedString = key.into();
        ui.window()
            .dispatch_event(slint::platform::WindowEvent::KeyPressed { text: text.clone() });
        ui.window()
            .dispatch_event(slint::platform::WindowEvent::KeyReleased { text });
        slint::platform::update_timers_and_animations();
    };
    key(slint::platform::Key::DownArrow);
    key(slint::platform::Key::Return);
    assert!(!ui.get_picker_open());
    let interactions = dir.join("picker");
    std::fs::create_dir(&interactions).unwrap();
    capture(&ui, &interactions, "replace-template");
    // Exercise the picker with a mix of confirmed and unbooted history.
    let history: Vec<_> = [
        None,
        Some("alpine:3.20"),
        Some("debian:bookworm-slim"),
        Some("ubuntu:24.04"),
    ]
    .into_iter()
    .enumerate()
    .map(|(i, image)| vmstudio_app::image_history::Entry {
        id: format!("{i:032x}"),
        vm: format!("vmstudio-{i}"),
        version: if i == 1 { "1.37.7" } else { "1.35.4" }.into(),
        image: image.map(vmstudio_app::image_history::canonical),
        created_ms: 10,
        boot_ms: (i < 2).then_some(1_796_070_000_000),
    })
    .collect();
    set_image_choices(&ui, &history, "1.35.4");
    ui.set_page(Page::Detail);
    slint::platform::update_timers_and_animations();
    ui.window().take_snapshot().unwrap();
    ui.set_page(Page::CreateBlank);
    ui.show().unwrap();
    slint::platform::update_timers_and_animations();
    ui.window().take_snapshot().unwrap();
    let click = |x, y| {
        let position = slint::LogicalPosition::new(x, y);
        ui.window()
            .dispatch_event(slint::platform::WindowEvent::PointerPressed { position, button });
        ui.window()
            .dispatch_event(slint::platform::WindowEvent::PointerReleased { position, button });
        slint::platform::update_timers_and_animations();
    };
    click(730., 119.);
    assert!(ui.get_picker_open(), "image picker opens");
    capture(&ui, &interactions, "image-picker");
    ui.show().unwrap();
    key(slint::platform::Key::DownArrow);
    key(slint::platform::Key::Return);
    assert_eq!(ui.get_draft().image, "docker.io/library/alpine:3.20");
    assert!(!ui.get_draft().network);
    for reference in [
        "docker.io/library/debian:bookworm-slim",
        "docker.io/library/ubuntu:24.04",
        "docker.io/library/ubuntu:24.04",
    ] {
        click(730., 119.);
        key(slint::platform::Key::DownArrow);
        key(slint::platform::Key::Return);
        assert_eq!(ui.get_draft().image, reference);
        assert!(!ui.get_draft().network);
    }
    assert!(ui.get_custom_image());
    capture(&ui, &interactions, "image-custom");
    let retained = ui.get_draft();
    ui.set_draft(Draft {
        image: "".into(),
        ..retained.clone()
    });
    capture(&ui, &interactions, "image-custom-empty");
    ui.set_draft(Draft {
        network: true,
        ..retained.clone()
    });
    click(730., 119.);
    for _ in 0..4 {
        key(slint::platform::Key::UpArrow);
    }
    key(slint::platform::Key::Return);
    assert!(ui.get_draft().image.is_empty());
    assert!(ui.get_draft().network);
    click(730., 119.);
    key(slint::platform::Key::DownArrow);
    key(slint::platform::Key::Return);
    assert_eq!(ui.get_draft().image, "docker.io/library/alpine:3.20");
    assert!(ui.get_draft().network);
    ui.set_page(Page::Detail);
    let suggestion = text.invoke_suggested_checkpoint("2026/11/28 19:44".into());
    let suggested = suggestion.clone();
    ui.global::<VmActions>()
        .on_suggest_checkpoint_name(move || suggested.clone());
    ui.set_detail_tab(DetailTab::Checkpoints);
    let count = |n| {
        ui.set_info(model(vec![RowInfo {
            checkpoint_count: n,
            ..running(&ui, name)
        }]));
    };
    count(2);
    ui.set_checkpoints(model(vec![saved(&text, 1), saved(&text, 2)]));
    snap("cp-normal");
    assert_eq!(ui.get_checkpoint_draft(), suggestion);
    ui.set_checkpoints(model(vec![]));
    count(0);
    snap("cp-empty");
    count(1);
    ui.set_checkpoints(model(vec![CheckpointRow {
        local_summary: text.invoke_cp_creating(),
        restore: false,
        remove: false,
        ..saved(&text, 1)
    }]));
    snap("cp-busy");
    ui.set_checkpoints(model(vec![]));
    count(0);
    ui.set_checkpoint_warning(fixture(
        "チェックポイントの一覧を読めません。",
        "Couldn’t read the checkpoint list.",
    ));
    snap("cp-error");
    ui.set_checkpoint_warning("".into());
    let mut cp: Vec<_> = (1..=20).map(|i| saved(&text, i)).collect();
    cp[0].name = "長いチェックポイント名".repeat(10).into();
    ui.set_checkpoints(model(cp));
    count(20);
    snap("cp-many");
    ui.set_detail_tab(DetailTab::Overview);

    ui.set_page(Page::Detail);
    ui.set_info(model(vec![]));
    ui.set_list_readiness(ListReadiness::Failed);
    ui.set_page(Page::Settings);
    ui.set_simulation(false);
    ui.set_active_version("1.35.4".into());
    ui.set_executables(model(vec![TemplateRow {
        label: "1.35.4 — C:\\VMStudio-test\\smolvm.exe".into(),
        value: r"C:\VMStudio-test\smolvm.exe".into(),
        usable: true,
    }]));
    ui.on_executable_available(|path, entries| {
        entries
            .iter()
            .any(|entry| entry.value == path && entry.usable)
    });
    ui.on_selected_executable(|path, entries| {
        use slint::Model;
        entries
            .iter()
            .find(|e| e.value == path)
            .map_or(path, |entry| entry.label)
    });
    ui.set_settings_path(r"C:\VMStudio-test\smolvm.exe".into());
    ui.set_templates(templates(2));
    snap("settings-normal");
    let versions = dir.join("versions");
    std::fs::create_dir(&versions).unwrap();
    let mut entries: Vec<_> = ui.get_executables().iter().collect();
    entries.push(TemplateRow {
        label: "1.37.7 — C:\\VMStudio-test\\new\\smolvm.exe".into(),
        value: r"C:\VMStudio-test\new\smolvm.exe".into(),
        usable: true,
    });
    entries.push(TemplateRow {
        label: "1.18.0 — C:\\VMStudio-test\\old\\smolvm.exe".into(),
        value: r"C:\VMStudio-test\old\smolvm.exe".into(),
        usable: false,
    });
    ui.set_executables(model(entries));
    capture(&ui, &versions, "missing-executable");
    ui.set_page(Page::AllCheckpoints);
    ui.set_checkpoints(model(vec![CheckpointRow {
        version: "1.37.7".into(),
        foreign_root: true,
        restore: false,
        ..saved(&text, 1)
    }]));
    capture(&ui, &versions, "foreign-checkpoint");
    ui.set_checkpoints(model(vec![]));
    ui.set_page(Page::Settings);
    ui.set_active_version("".into());
    ui.set_executables(model(vec![]));
    ui.set_settings_path("".into());
    ui.set_templates(templates(0));
    snap("settings-empty");
    ui.set_page(Page::Detail);
    // Backend setup errors are shown in the main window after applying settings.
    for (case, message) in [
        (
            "settings-version",
            text.invoke_config_version_found("1.18.0".into()),
        ),
        ("settings-missing", text.invoke_config_not_found()),
    ] {
        render(
            &ui,
            &View {
                failure: Some(crate::worker::FEEDBACK.message(
                    vmstudio_app::feedback::FailureKind::Configuration(
                        if case == "settings-version" {
                            vmstudio_app::feedback::ConfigurationError::FoundVersion(
                                "1.18.0".into(),
                            )
                        } else {
                            vmstudio_app::feedback::ConfigurationError::NotFound
                        },
                    ),
                )),
                ..View::default()
            },
            "",
        );
        assert_eq!(ui.get_failure_description(), message);
        assert!(ui.get_message().is_empty());
        snap(case);
    }

    ui.set_page(Page::Detail);
    ui.set_simulation(true);
    render(&ui, &View::default(), "");
    ui.set_info(model(vec![running(&ui, name)]));
    slint::platform::update_timers_and_animations();
    ui.set_modal_open(true);
    ui.set_confirm_danger(true);
    ui.set_confirm_action(text.invoke_delete());
    ui.set_confirm_paragraphs(confirmation_paragraphs(
        &crate::presentation::delete_consequences(&ui.global::<Messages>(), ""),
    ));
    for (case, vm) in [("delete-normal", name), ("delete-long", long.as_str())] {
        ui.set_confirm_title(text.invoke_confirm_delete_vm());
        ui.set_confirm_target(text.invoke_target_vm(vm.into()));
        snap(case);
    }
    ui.set_confirm_title(text.invoke_confirm_delete_vm());
    ui.set_confirm_target(text.invoke_target_vm(name.into()));
    ui.set_confirm_paragraphs(confirmation_paragraphs(
        &crate::presentation::delete_consequences(
            &ui.global::<Messages>(),
            &crate::presentation::confirmation(
                &ui.global::<Messages>(),
                &vmstudio_app::checkpoints::SourceCheckpoints {
                    ids: ["first", "second"].into_iter().map(String::from).collect(),
                    known_bytes: 45_700_000,
                    unknown_size: true,
                    ..Default::default()
                },
            ),
        ),
    ));
    snap("delete-with-checkpoints");
    ui.set_confirm_danger(false);
    ui.set_confirm_branch(true);
    ui.set_confirm_action(text.invoke_action_branch());
    ui.set_confirm_paragraphs(confirmation_paragraphs(&disks::branch_message(
        &ui.global::<Messages>(),
        &running(&ui, name),
        true,
    )));
    let weak = ui.as_weak();
    ui.on_name_issue(move |name, rows| {
        weak.upgrade()
            .map(|ui| create_pane::name_issue(&ui.global::<Messages>(), &name, &rows))
            .unwrap_or_default()
    });
    for (case, vm, child) in [
        ("branch-normal", name, "vmstudio-demo-branch-1"),
        ("branch-error", name, "invalid name"),
        ("branch-long", long.as_str(), "vmstudio-child"),
    ] {
        ui.set_confirm_title(text.invoke_confirm_branch());
        ui.set_confirm_target(text.invoke_target_vm(vm.into()));
        ui.set_branch_name(child.into());
        snap(case);
    }
    ui.set_confirm_branch(false);
    ui.set_confirm_danger(true);
    ui.set_confirm_action(text.invoke_delete());
    ui.set_confirm_paragraphs(confirmation_paragraphs(&fixture(
        "保存ファイルを削除します。この操作は元に戻せません。元の VM は残ります。",
        "The checkpoint file will be permanently deleted. The source VM will remain.",
    )));
    for (case, item) in [
        ("confirm-normal", "作業前"),
        ("confirm-long", long.as_str()),
    ] {
        ui.set_confirm_title(text.invoke_confirm_delete_checkpoint());
        ui.set_confirm_target(text.invoke_target_checkpoint(item.into()));
        snap(case);
    }
    ui.set_modal_open(false);
    let profile = dir.join("template-profile");
    std::fs::create_dir(&profile).unwrap();
    let store = std::rc::Rc::new(std::cell::RefCell::new(
        vmstudio_app::templates::Templates::load(
            Some(profile.clone()),
            HostLimits {
                logical_cpus: 4,
                physical_memory_mib: 8192,
            },
        ),
    ));
    store
        .borrow_mut()
        .add(vmstudio_app::templates::Template {
            storage_gib: None,
            overlay_gib: None,
            name: "開発環境".to_owned(),
            image: String::new(),
            cpus: 1,
            memory_mib: 512,
            network: false,
            egress: Default::default(),
        })
        .unwrap();
    dialogs::install(&ui, &tx, None, store);
    apply_capabilities(&ui, vmstudio_backend_smolvm::codec::CAPABILITIES);
    set_image_choices(&ui, &[], "");
    ui.set_page(Page::CreateFrom);
    ui.set_from_name("vmstudio-restored".into());
    snap("storage-create-from");
    ui.set_page(Page::Detail);
    ui.set_info(model(vec![RowInfo {
        branchable: true,
        ..running(&ui, name)
    }]));
    ui.invoke_ask_branch(name.into());
    assert!(ui.get_confirm_paragraphs().iter().any(|s| s.contains(
        fixture(
            "引き継ぐ容量: ディスク 20 GiB(既定)",
            "Inherited limits: data disk 20 GiB (default)"
        )
        .as_str()
    )));
    snap("storage-branch");
    ui.invoke_answer_confirm(false);
    let focus_before_menu = ui.global::<VmActions>().get_focus_target();
    for (case, row) in [
        ("storage-menu-running", running(&ui, name)),
        (
            "storage-menu-unknown",
            RowInfo {
                storage: disks::field(
                    &ui.global::<Messages>(),
                    vmstudio_domain::DiskLimit::Unknown,
                ),
                running: false,
                stop: false,
                start: true,
                tone: StatusTone::Stopped,
                status: text.invoke_status_stopped(),
                grow_block: text.invoke_refresh_disk(),
                ..running(&ui, name)
            },
        ),
    ] {
        let reason = row.grow_block.clone();
        let grow_y = if row.running { 220. } else { 156. };
        ui.set_info(model(vec![row]));
        ui.show().unwrap();
        ui.window().take_snapshot().unwrap();
        click(930., 30.);
        assert_eq!(ui.get_menu_index(), 0);
        ui.window().take_snapshot().unwrap();
        let tip = ui.global::<HelpTip>();
        ui.window()
            .dispatch_event(slint::platform::WindowEvent::PointerMoved {
                position: slint::LogicalPosition::new(840., grow_y),
            });
        slint::platform::update_timers_and_animations();
        assert_eq!(tip.get_message(), reason);
        snap(case);
        ui.window()
            .dispatch_event(slint::platform::WindowEvent::PointerExited);
        tip.invoke_dismiss();
        ui.set_menu_index(-1);
    }
    ui.set_page(Page::Settings);
    ui.invoke_ask_delete_template(0);
    assert!(ui.get_modal_open());
    snap("confirm-template");
    ui.invoke_answer_confirm(false);
    ui.set_page(Page::Detail);
    for (case, storage) in [
        ("grow-normal", 2),
        ("grow-at-limit", 32),
        ("grow-external-limit", 1024),
    ] {
        let row = RowInfo {
            storage: disks::field(
                &ui.global::<Messages>(),
                vmstudio_domain::DiskLimit::Explicit(storage),
            ),
            overlay: disks::field(
                &ui.global::<Messages>(),
                vmstudio_domain::DiskLimit::VersionDefault(10),
            ),
            grow_block: "".into(),
            running: false,
            stop: false,
            start: true,
            status: text.invoke_status_stopped(),
            tone: StatusTone::Stopped,
            ..running(&ui, name)
        };
        ui.set_info(model(vec![row]));
        ui.show().unwrap();
        ui.window().take_snapshot().unwrap();
        ui.window()
            .dispatch_event(slint::platform::WindowEvent::WindowActiveChanged(true));
        ui.invoke_ask_grow(name.into());
        assert!(ui.get_modal_open());
        assert_eq!(ui.get_grow_source().storage.reason.is_empty(), storage < 32);
        assert!(ui.get_grow_source().overlay.reason.is_empty());
        ui.show().unwrap();
        ui.window().take_snapshot().unwrap();
        let original = ui.get_new_storage();
        for _ in 0..4 {
            key(slint::platform::Key::Tab);
            ui.window()
                .dispatch_event(slint::platform::WindowEvent::KeyPressed { text: "3".into() });
            ui.window()
                .dispatch_event(slint::platform::WindowEvent::KeyReleased { text: "3".into() });
            slint::platform::update_timers_and_animations();
        }
        assert_eq!(
            ui.get_new_storage() == original,
            storage >= 32,
            "Tab edits only an eligible data field"
        );
        assert_ne!(
            ui.get_new_overlay(),
            "10",
            "Tab reaches the editable system field"
        );
        ui.invoke_answer_confirm(false);
        ui.invoke_ask_grow(name.into());
        ui.set_new_overlay("11".into());
        snap(case);
        ui.invoke_answer_confirm(false);
    }
    let stopped = RowInfo {
        running: false,
        stop: false,
        status: text.invoke_status_stopped(),
        tone: StatusTone::Stopped,
        storage: disks::field(
            &ui.global::<Messages>(),
            vmstudio_domain::DiskLimit::Explicit(2),
        ),
        overlay: disks::field(
            &ui.global::<Messages>(),
            vmstudio_domain::DiskLimit::Explicit(1),
        ),
        ..running(&ui, name)
    };
    ui.set_info(model(vec![RowInfo {
        status: text.invoke_status_growing(),
        tone: StatusTone::Busy,
        ..stopped.clone()
    }]));
    snap("grow-busy");
    ui.set_info(model(vec![stopped]));
    let partial = vmstudio_app::feedback::Feedback(|| None)
        .operation(
            &vmstudio_backend_smolvm::codec::CODEC,
            name,
            vmstudio_domain::Operation::GrowDisks,
            &Err(vmstudio_app::controller::RequestError::DiskMismatch {
                storage: Some(true),
                overlay: Some(false),
            }),
            Default::default(),
        )
        .unwrap();
    let failure = messages::failure(&ui, &partial);
    ui.set_banner_action(failure.recovery.into());
    ui.set_failure_heading(failure.summary.into());
    ui.set_failure_description(failure.description.into());
    ui.set_failure_detail(failure.detail.into());
    assert_eq!(ui.get_banner_action(), BannerAction::Dismiss);
    snap("grow-partial");
    ui.set_banner_action(BannerAction::Refresh);
    ui.set_failure_heading("".into());
    ui.set_failure_description("".into());
    ui.set_failure_detail("".into());
    ui.global::<VmActions>().set_focus_target(focus_before_menu);
    ui.invoke_focus_list();
    ui.window()
        .dispatch_event(slint::platform::WindowEvent::WindowActiveChanged(false));
    std::fs::remove_file(profile.join("templates.json")).unwrap();
    std::fs::remove_file(profile.join("templates.lock")).unwrap();
    std::fs::remove_dir(profile).unwrap();
    ui.set_info(model(vec![RowInfo {
        uncertain: true,
        network_editable: true,
        network_plain: true,
        network_known: true,
        ..running(&ui, name)
    }]));
    ui.set_can_reset(true);
    ui.invoke_ask_reset();
    assert!(ui.get_modal_open());
    snap("confirm-reset");
    ui.invoke_answer_confirm(false);
    ui.global::<VmActions>().invoke_ask_release();
    assert!(ui.get_modal_open());
    snap("confirm-release");
    ui.invoke_answer_confirm(false);
    ui.global::<VmActions>()
        .invoke_change_network(name.into(), true);
    assert!(ui.get_modal_open());
    snap("confirm-network");
    ui.invoke_answer_confirm(false);
    ui.set_can_reset(false);
    ui.set_info(model(vec![running(&ui, name)]));
    checkpoints::install(&ui, &tx);
    ui.set_detail_tab(DetailTab::Checkpoints);
    slint::platform::update_timers_and_animations();
    ui.window().take_snapshot().unwrap();
    let overlong = "名前".repeat(65);
    for (case, cp) in [
        ("save-empty", ""),
        ("save-error", overlong.as_str()),
        ("save-normal", "作業前"),
        ("save-long", long.as_str()),
    ] {
        ui.set_checkpoint_draft(cp.into());
        snap(case);
        assert_eq!(ui.get_checkpoint_draft(), cp);
    }
    ui.set_page(Page::Settings);
    ui.set_templates(model(vec![]));
    snap("settings-simulation");
    ui.set_templates_unreadable(true);
    ui.set_template_message(text.invoke_templates_read_error());
    snap("templates-unreadable");
    let details = dir.join("details");
    std::fs::create_dir(&details).unwrap();
    ui.show().unwrap();
    click(905., 221.);
    capture(&ui, &details, "templates");
    ui.set_templates_unreadable(false);
    ui.set_template_message("".into());
    ui.set_page(Page::CreateBlank);
    ui.set_custom_image(false);
    ui.set_draft(retained);
    ui.set_create_error(ui.global::<Messages>().invoke_create_unknown());
    snap("create-retained");
    ui.set_page(Page::Detail);
    ui.set_info(model(vec![]));
    ui.set_list_readiness(ListReadiness::Loading);
    snap("main-loading");
    ui.set_journal_unreadable(true);
    ui.set_can_reset(true);
    ui.set_log_warning(fixture(
        "操作ログを書き込めません。",
        "Couldn’t write the activity log.",
    ));
    ui.set_message(text.invoke_notice_read_journal());
    snap("journal-readonly");
    ui.set_failure_heading(fixture(
        "一覧を取得できませんでした。",
        "Couldn’t get the list.",
    ));
    ui.set_failure_description(fixture(
        "一覧の取得を再試行してください。",
        "Try loading the list again.",
    ));
    snap("multiple-warnings");
    ui.show().unwrap();
    // The details button moves when the neighboring reset action is translated.
    let details_button =
        i_slint_backend_testing::ElementHandle::find_by_element_id(&ui, "InfoBar::banner-details")
            .find(|button| button.size().width > 0.)
            .expect("journal details button");
    let pos = details_button.absolute_position();
    let size = details_button.size();
    click(pos.x + size.width / 2., pos.y + size.height / 2.);
    assert!(!ui.get_modal_open());

    capture(&ui, &details, "journal");
    let compact = dir.join("compact");
    std::fs::create_dir(&compact).unwrap();
    capture_at_size(&ui, &compact, "journal", (730., 480.));
    ui.set_journal_unreadable(false);
    ui.set_log_warning("".into());
    ui.set_failure_heading("".into());
    ui.set_page(Page::AllCheckpoints);
    ui.set_checkpoints(model(vec![CheckpointRow {
        origin: text.invoke_source_deleted("vmstudio-demo".into()),
        condition: text.invoke_unverified(),
        restore: false,
        ..saved(&text, 1)
    }]));
    ui.set_list_readiness(ListReadiness::Ready);
    ui.set_can_reset(false);
    ui.set_message("".into());
    snap("orphan-no-machines");
}

#[test]
#[ignore = "captures the scrollable pages at both supported test widths"]
fn capture_scrollable_pages() {
    use slint::platform::WindowEvent;
    let out = std::path::PathBuf::from(std::env::var_os("VMSTUDIO_SCREEN_DIR").unwrap());
    let ui = offscreen_shell();
    super::typography::install(&ui);
    let text = ui.global::<Messages>();
    ui.set_list_readiness(ListReadiness::Ready);
    let name = "vmstudio-demo";
    for (lang, code) in [("ja", "ja"), ("en", "")] {
        slint::select_bundled_translation(code).unwrap();
        ui.set_page(Page::Detail);
        ui.set_simulation(true);
        for (case, label) in [
            ("network", text.invoke_status_network()),
            ("waiting", text.invoke_status_waiting()),
            ("frozen", text.invoke_status_frozen()),
            ("running", text.invoke_status_running()),
        ] {
            let mut row = running(&ui, "vmstudio-build-tools-linux-x86-64");
            if case != "running" {
                row.stop = false;
                row.running = false;
                row.tone = if case == "frozen" {
                    StatusTone::Stopped
                } else {
                    StatusTone::Busy
                };
            }
            row.status = label;
            ui.set_info(model(vec![row]));
            ui.set_selected(0);
            ui.set_detail_tab(DetailTab::Overview);
            // Measure the actual transition for each translation and status.
            ui.show().unwrap();
            let button_y = |width: u32| {
                ui.window()
                    .set_size(slint::LogicalSize::new(width as f32, 480.));
                slint::platform::update_timers_and_animations();
                ui.window().take_snapshot().unwrap();
                i_slint_backend_testing::ElementHandle::find_by_element_id(
                    &ui,
                    "VmDetails::detail-power",
                )
                .find(|button| button.size().width > 0.)
                .expect("power button")
                .absolute_position()
                .y
            };
            let (mut low, mut high) = (730, 1360);
            let top = button_y(high);
            assert!(button_y(low) > top);
            while high - low > 1 {
                let mid = low + (high - low) / 2;
                if button_y(mid) > top {
                    low = mid;
                } else {
                    high = mid;
                }
            }
            let mut widths = vec![730, 960, low, high];
            widths.sort_unstable();
            widths.dedup();
            for width in widths {
                capture_at_size(
                    &ui,
                    &out,
                    &format!("{lang}-{width}-header-{case}"),
                    (width as f32, 480.),
                );
            }
        }
        for (w, h) in [(730., 480.), (960., 600.)] {
            let snap = |state: &str, delta_y: f32| {
                ui.show().unwrap();
                ui.window().set_size(slint::LogicalSize::new(w, h));
                slint::platform::update_timers_and_animations();
                ui.window().take_snapshot().unwrap();
                // Let initial focus scroll the name field into view before wheel input.
                i_slint_backend_testing::testing_backend::mock_elapsed_time(260);
                slint::platform::update_timers_and_animations();
                ui.window().take_snapshot().unwrap();
                let position = slint::LogicalPosition::new(355., 250.);
                ui.window()
                    .dispatch_event(WindowEvent::PointerMoved { position });
                for _ in 0..5 {
                    ui.window().dispatch_event(WindowEvent::PointerScrolled {
                        position,
                        delta_x: 0.,
                        delta_y: delta_y.signum() * 160.,
                    });
                    i_slint_backend_testing::testing_backend::mock_elapsed_time(240);
                    slint::platform::update_timers_and_animations();
                    ui.window().take_snapshot().unwrap();
                }
                // Reapplying the window size here can scroll the focused name field back into view.
                if state == "create" {
                    let label = if lang == "ja" {
                        "接続先を追加"
                    } else {
                        "Add destination"
                    };
                    let button = i_slint_backend_testing::ElementHandle::find_by_accessible_label(
                        &ui, label,
                    )
                    .find(|b| b.size().width > 0.)
                    .unwrap();
                    let y = button.absolute_position().y;
                    assert!(
                        y > 0. && y + button.size().height < h,
                        "{lang} {w} add button y={y}"
                    );
                }
                save_snapshot(&ui, &out, &format!("{lang}-{w}-{state}"));
            };
            ui.set_simulation(true);
            ui.set_page(Page::Detail);
            ui.set_info(model(vec![RowInfo {
                checkpoint_count: 15,
                network_configured: true,
                network_plain: false,
                network_snapshot: "{}".into(),
                ..running(&ui, name)
            }]));
            ui.set_selected(0);
            ui.set_detail_tab(DetailTab::Overview);
            snap("overview", 10000.);
            snap("overview-bottom", -10000.);
            ui.set_checkpoints(model((1..=15).map(|i| saved(&text, i)).collect()));
            ui.set_detail_tab(DetailTab::Checkpoints);
            snap("checkpoints", 10000.);
            ui.set_page(Page::CreateBlank);
            set_image_choices(&ui, &[], "");
            ui.set_draft(Draft {
                name: name.into(),
                cpu: "1".into(),
                memory: "1024".into(),
                storage: "20".into(),
                overlay: "10".into(),
                ..Default::default()
            });
            snap("create", -10000.);
            let mut draft = ui.get_draft();
            draft.destinations = super::egress::encode(&vmstudio_domain::egress::EgressSelection {
                items: vec!["npm".into()],
                ..Default::default()
            });
            ui.set_draft(draft);
            snap("create-restricted", 10000.);
            ui.set_page(Page::Settings);
            ui.set_simulation(false);
            ui.set_active_version("1.46.5".into());
            ui.set_templates(model(
                (1..=12)
                    .map(|i| TemplateRow {
                        label: format!("template-{i}").into(),
                        value: i.to_string().into(),
                        usable: true,
                    })
                    .collect(),
            ));
            snap("settings", 10000.);
            ui.set_templates(model(vec![]));
        }
    }
}

#[test]
fn both_checkpoint_actions_are_reachable_at_minimum_width() {
    use slint::platform::{PointerEventButton, WindowEvent};
    use std::{cell::Cell, rc::Rc};
    let ui = offscreen_shell();
    super::typography::install(&ui);
    let text = ui.global::<Messages>();
    ui.set_list_readiness(ListReadiness::Ready);
    ui.set_page(Page::Detail);
    ui.set_info(model(vec![RowInfo {
        checkpoint_count: 1,
        ..running(&ui, "vmstudio-demo")
    }]));
    ui.set_selected(0);
    // Let the VM change reset the detail tab before opening checkpoints.
    slint::platform::update_timers_and_animations();
    ui.set_detail_tab(DetailTab::Checkpoints);
    let restored = Rc::new(Cell::new(false));
    let renamed = Rc::new(Cell::new(false));
    let observed = restored.clone();
    ui.global::<VmActions>()
        .on_restore_checkpoint(move |id, _| {
            assert_eq!(id, format!("{:032x}", 1).as_str());
            observed.set(true);
        });
    let observed = renamed.clone();
    ui.global::<VmActions>().on_rename_checkpoint(move |id, _| {
        assert_eq!(id, format!("{:032x}", 1).as_str());
        observed.set(true);
    });
    ui.show().unwrap();
    ui.window().set_size(slint::LogicalSize::new(730., 480.));
    let click = |x, y| {
        slint::platform::update_timers_and_animations();
        ui.window().take_snapshot().unwrap();
        let position = slint::LogicalPosition::new(x, y);
        let button = PointerEventButton::Left;
        ui.window()
            .dispatch_event(WindowEvent::PointerPressed { position, button });
        ui.window()
            .dispatch_event(WindowEvent::PointerReleased { position, button });
    };
    for lang in ["ja", ""] {
        slint::select_bundled_translation(lang).unwrap();
        ui.set_checkpoints(model(vec![saved(&text, 1)]));
        // At 730 the action buttons occupy the second header line.
        let header_offset = 36.;
        click(625., 154. + header_offset);
        assert!(restored.replace(false), "restore: {lang}");
        click(690., 154. + header_offset);
        click(676., 204. + header_offset);
        assert!(renamed.replace(false), "more actions and rename: {lang}");
    }
}

fn timeout_view(operation: Operation) -> View {
    View {
        rows: vec![vmstudio_app::controller::VmRow {
            name: "vmstudio-demo".into(),
            state: State::Unknown,
            details: Default::default(),
            network_editable: false,
            children: vec![],
            lineage_complete: true,
            processing: Some(operation),
            uncertain: false,
            timed_out: true,
            offered: &[],
        }],
        inventory: Some(Ok(false)),
        ..Default::default()
    }
}

#[test]
fn probe_recovery_selects_the_first_vm_without_changing_version_switch_selection() {
    let ui = offscreen_shell();
    let mut view = timeout_view(Operation::Start);
    ui.set_selected(-1);
    render(&ui, &view, "");
    assert_eq!(ui.get_selected(), -1);
    view.recovered = true;
    render(&ui, &view, "");
    assert_eq!(ui.get_vm_name(), "vmstudio-demo");
}

#[test]
fn pending_creation_and_start_show_the_timeout_until_completion() {
    let ui = offscreen_shell();
    super::typography::install(&ui);
    let (tx, _rx) = crate::worker::channel();
    for (lang, label) in [("ja", "ja"), ("", "en")] {
        slint::select_bundled_translation(lang).unwrap();
        set_image_choices(&ui, &[], "");
        create_pane::install(
            &ui,
            &tx,
            HostLimits {
                logical_cpus: 4,
                physical_memory_mib: 8192,
            },
        );
        let reason = ui.global::<Messages>().invoke_reason_timeout();
        let shot = |name: &str| {
            if let Some(dir) = std::env::var_os("VMSTUDIO_TIMEOUT_SHOTS") {
                for (width, height) in [(960, 600), (730, 480)] {
                    capture_at_size(
                        &ui,
                        Path::new(&dir),
                        &format!("{label}-{name}-{width}"),
                        (width as f32, height as f32),
                    );
                }
            }
        };
        ui.set_page(Page::Detail);
        render(&ui, &timeout_view(Operation::Start), "vmstudio-demo");
        assert_eq!(ui.get_info().row_data(0).unwrap().reason, reason);
        assert!(ui.get_pending_reason().is_empty());
        shot("start");

        ui.set_page(Page::CreateBlank);
        ui.set_draft(Draft {
            name: "vmstudio-demo".into(),
            storage: "20".into(),
            overlay: "10".into(),
            cpu: "1".into(),
            memory: "1024".into(),
            ..Default::default()
        });
        ui.set_pending(true);
        let mut view = timeout_view(Operation::Create);
        view.rows[0].timed_out = false;
        view.rows[0].state = State::Absent;
        render(&ui, &view, "");
        assert!(ui.get_pending_reason().is_empty());
        render(&ui, &timeout_view(Operation::Create), "");
        assert_eq!(ui.get_pending_reason(), reason);
        shot("create");
        ui.set_pending(false);
        render(&ui, &View::default(), "");
        assert!(ui.get_pending_reason().is_empty());
    }
}

fn render_network(ui: &Shell, network: NetworkSetting, processing: Option<Operation>) {
    let name = "vmstudio-network";
    let row = vmstudio_app::controller::VmRow {
        name: name.into(),
        state: if processing == Some(Operation::Start) {
            State::Stopped
        } else {
            State::Running
        },
        details: vmstudio_domain::MachineDetails {
            network,
            resources: Some((2, 768)),
            ..Default::default()
        },
        network_editable: false,
        children: vec![],
        lineage_complete: true,
        processing,
        uncertain: false,
        timed_out: false,
        offered: &[],
    };
    render(
        ui,
        &View {
            rows: vec![row],
            inventory: Some(Ok(false)),
            ..Default::default()
        },
        name,
    );
}

#[test]
fn network_guidance_tracks_the_setting_even_when_the_switch_is_busy() {
    let ui = offscreen_shell();
    for processing in [
        None,
        Some(Operation::Start),
        Some(Operation::Stop),
        Some(Operation::SetNetwork),
    ] {
        for (network, plain) in [
            (NetworkSetting::Plain(false), true),
            (NetworkSetting::Plain(true), true),
            (NetworkSetting::Unknown, false),
            (NetworkSetting::Configured, false),
        ] {
            render_network(&ui, network, processing);
            let row = ui.get_info().row_data(0).unwrap();
            assert_eq!(row.network_plain, plain);
            assert_eq!(
                row.network_known,
                plain && processing != Some(Operation::SetNetwork)
            );
            assert_eq!(row.network_on, network == NetworkSetting::Plain(true));
            assert!(!row.network_editable);
        }
    }
}

fn agent_row(ui: &Shell, items: &[&str]) -> RowInfo {
    RowInfo {
        network_known: false,
        network_plain: false,
        network_configured: true,
        destination_editable: true,
        network_snapshot: "fixture".into(),
        destination_draft: super::egress::encode(&vmstudio_domain::egress::EgressSelection {
            items: items.iter().map(|id| id.to_string()).collect(),
            ..Default::default()
        }),
        ..running(ui, "vmstudio-network")
    }
}

fn visible_control(ui: &Shell, label: &str) -> i_slint_backend_testing::ElementHandle {
    i_slint_backend_testing::ElementHandle::find_by_accessible_label(ui, label)
        .find(|item| item.size().width > 0.)
        .unwrap_or_else(|| panic!("missing control: {label}"))
}

#[test]
fn last_agent_cannot_be_removed_from_a_live_policy() {
    let ui = offscreen_shell();
    ui.set_list_readiness(ListReadiness::Ready);
    ui.set_page(Page::Detail);
    for (code, reason) in [
        ("", "Keep at least one destination. Create a new VM for offline use."),
        ("ja", "接続先をすべて外すことはできません。外部通信を使わない場合は、VM を新しく作成してください。"),
    ] {
        slint::select_bundled_translation(code).unwrap();
        for (id, label) in [("claude-code", "Claude Code"), ("codex", "Codex")] {
            for only in [true, false] {
                let items = if only { vec![id] } else { vec![id, "npm"] };
                ui.set_info(model(vec![agent_row(&ui, &items)]));
                ui.set_selected(0);
                ui.show().unwrap();
                slint::platform::update_timers_and_animations();
                ui.window().take_snapshot().unwrap();
                let control = visible_control(&ui, label);
                assert_eq!(control.accessible_checked(), Some(true));
                assert_eq!(control.accessible_enabled(), Some(!only));
                if only {
                    assert_eq!(control.accessible_description().unwrap(), reason);
                }
            }
        }
    }
}

fn capture_agent_list(ui: &Shell, lang: &str, page: &str) {
    use slint::platform::WindowEvent;
    for (key, size, flag) in [
        ("wide", (960., 600.), "VMSTUDIO_SCREEN_DIR"),
        ("compact", (730., 480.), "VMSTUDIO_SCREEN_MIN_DIR"),
    ] {
        let Some(path) = std::env::var_os(flag) else {
            continue;
        };
        let dir = Path::new(&path);
        ui.show().unwrap();
        ui.window()
            .set_size(slint::LogicalSize::new(size.0, size.1));
        let settle = || {
            slint::platform::update_timers_and_animations();
            i_slint_backend_testing::testing_backend::mock_elapsed_time(320);
            slint::platform::update_timers_and_animations();
            ui.window().take_snapshot().unwrap();
        };
        let position = slint::LogicalPosition::new(510., 300.);
        let scroll = |delta_y| {
            ui.window()
                .dispatch_event(WindowEvent::PointerMoved { position });
            ui.window().dispatch_event(WindowEvent::PointerScrolled {
                position,
                delta_x: 0.,
                delta_y,
            });
            settle();
        };
        settle();
        scroll(2000.);
        if page == "create" {
            assert!(!ui.get_memory_note().is_empty());
            save_snapshot(ui, dir, &format!("{lang}-create-agent-memory"));
            ui.show().unwrap();
            settle();
        }
        let first = visible_control(ui, "Claude Code");
        // Keep the group heading below the fixed two-line toolbar at minimum width.
        scroll(180. - first.absolute_position().y);
        let destinations_label = |label: &str| {
            if lang == "ja" {
                format!("{label} の接続先")
            } else {
                format!("Destinations for {label}")
            }
        };
        for label in ["Claude Code", "Codex", "GitHub", "npm", "PyPI", "crates.io"] {
            let control = visible_control(ui, label);
            let pos = control.absolute_position();
            assert!(
                pos.y >= 0. && pos.y + control.size().height <= size.1,
                "{page} {key} {label} {pos:?}"
            );
            visible_control(ui, &destinations_label(label));
        }
        save_snapshot(ui, dir, &format!("{lang}-{page}-agents"));
        for (label, id) in [("Claude Code", "claude"), ("Codex", "codex")] {
            ui.show().unwrap();
            settle();
            let name = destinations_label(label);
            let button = visible_control(ui, &name);
            button.invoke_accessible_default_action();
            settle();
            save_snapshot(ui, dir, &format!("{lang}-{page}-agent-{id}"));
            ui.show().unwrap();
            settle();
            visible_control(ui, &name).invoke_accessible_default_action();
            settle();
        }
    }
    ui.window().set_size(slint::LogicalSize::new(960., 600.));
}

fn capture_github_hosts(ui: &Shell, out: &Path, lang: &str, page: &str) {
    use slint::platform::{PointerEventButton, WindowEvent};
    let label = if lang == "ja" {
        "GitHub の接続先"
    } else {
        "Destinations for GitHub"
    };
    ui.show().unwrap();
    slint::platform::update_timers_and_animations();
    ui.window().take_snapshot().unwrap();
    let toggle = || {
        let item = i_slint_backend_testing::ElementHandle::find_by_accessible_label(ui, label)
            .find(|item| item.size().width > 0.)
            .expect("GitHub destinations button");
        let pos = item.absolute_position();
        let size = item.size();
        let position =
            slint::LogicalPosition::new(pos.x + size.width / 2., pos.y + size.height / 2.);
        let button = PointerEventButton::Left;
        ui.window()
            .dispatch_event(WindowEvent::PointerMoved { position });
        ui.window()
            .dispatch_event(WindowEvent::PointerPressed { position, button });
        ui.window()
            .dispatch_event(WindowEvent::PointerReleased { position, button });
        slint::platform::update_timers_and_animations();
        ui.window().take_snapshot().unwrap();
    };
    toggle();
    let position = slint::LogicalPosition::new(565., 410.);
    ui.window()
        .dispatch_event(WindowEvent::PointerMoved { position });
    ui.window().dispatch_event(WindowEvent::PointerScrolled {
        position,
        delta_x: 0.,
        delta_y: -160.,
    });
    capture(ui, out, &format!("{lang}-{page}-github-hosts"));
    ui.show().unwrap();
    slint::platform::update_timers_and_animations();
    ui.window().take_snapshot().unwrap();
    toggle();
}

#[test]
#[ignore = "writes the destination editor states to an explicitly supplied directory"]
fn capture_destination_states() {
    use slint::platform::WindowEvent;
    use vmstudio_domain::egress::{Destination, HostMatch};
    let out = std::env::var_os("VMSTUDIO_SCREEN_DIR").expect("set an empty screenshot directory");
    let out = Path::new(&out);
    assert!(out.read_dir().unwrap().next().is_none());
    let ui = offscreen_shell();
    super::typography::install(&ui);
    ui.set_simulation(true);
    ui.set_list_readiness(ListReadiness::Ready);
    let (tx, _rx) = crate::worker::channel();
    let name = "vmstudio-network";
    let hosts = |count| {
        (0..count)
            .map(|i| {
                Destination::new(
                    &format!("service-{i}.example"),
                    if i == 1 {
                        HostMatch::WithSubdomains
                    } else {
                        HostMatch::Exact
                    },
                )
                .unwrap()
            })
            .collect::<Vec<_>>()
    };
    for (lang, code) in [("ja", "ja"), ("en", "")] {
        slint::select_bundled_translation(code).unwrap();
        // As at startup, resolve the host limits after choosing the catalog.
        create_pane::install(
            &ui,
            &tx,
            HostLimits {
                logical_cpus: 4,
                physical_memory_mib: 8192,
            },
        );
        let (cpu, memory) = if lang == "ja" {
            ("1〜4 vCPU", "256〜4096 MiB")
        } else {
            ("1–4 vCPU", "256–4096 MiB")
        };
        assert_eq!(ui.get_cpu_range(), cpu);
        assert_eq!(ui.get_memory_range(), memory);
        set_image_choices(&ui, &[], "");
        ui.set_selected(-1);
        ui.set_info(model(vec![]));
        ui.set_page(Page::Detail);
        ui.set_other_roots(true);
        capture(&ui, out, &format!("{lang}-other-versions"));
        ui.set_other_roots(false);
        let text = ui.global::<Messages>();
        let stopped = |name: &str| RowInfo {
            name: name.into(),
            tone: StatusTone::Stopped,
            status: text.invoke_status_stopped(),
            ..Default::default()
        };
        ui.set_info(model(vec![
            RowInfo {
                image: "alpine:3.20".into(),
                network_on: true,
                checkpoint_count: 3,
                memory: "2048 MiB".into(),
                ..running(&ui, "api-dev")
            },
            stopped("build-tools"),
            running(&ui, "docs-preview"),
            stopped("integration-tests"),
            stopped("playground"),
        ]));
        ui.set_selected(0);
        ui.set_usage_text(text.invoke_usage_compact("3.2%".into(), "184".into()));
        capture_at_size(&ui, out, &format!("machines-{lang}"), (1080., 740.));
        ui.set_usage_text("".into());
        ui.set_selected(-1);
        ui.set_info(model(vec![]));
        for (state, n) in [
            ("empty", 0),
            ("unrestricted", 0),
            ("selected", 2),
            ("packages", 0),
            ("github", 0),
            ("agents", 0),
            ("conflict", 0),
            ("many", 7),
            ("busy", 1),
            ("error", 1),
        ] {
            ui.set_page(Page::CreateBlank);
            ui.set_draft(Draft {
                name: name.into(),
                cpu: "1".into(),
                memory: "1024".into(),
                storage: "20".into(),
                overlay: "10".into(),
                network: state == "unrestricted",
                destinations: super::egress::encode(&vmstudio_domain::egress::EgressSelection {
                    destinations: if state == "conflict" {
                        vec![Destination::new("pypi.org", HostMatch::WithSubdomains).unwrap()]
                    } else {
                        hosts(n)
                    },
                    items: if state == "packages" {
                        ["npm", "pypi", "crates-io"].map(String::from).to_vec()
                    } else if state == "agents" {
                        vec!["claude-code".into(), "codex".into()]
                    } else if state == "github" {
                        vec!["github".into()]
                    } else {
                        Vec::new()
                    },
                }),
                ..Default::default()
            });
            ui.set_pending(state == "busy");
            ui.set_create_error(if state == "error" {
                ui.global::<Messages>().invoke_check_input()
            } else {
                Default::default()
            });
            if state == "agents" {
                capture_agent_list(&ui, lang, "create");
                continue;
            }
            ui.show().unwrap();
            ui.window().set_size(slint::LogicalSize::new(960., 600.));
            slint::platform::update_timers_and_animations();
            ui.window().take_snapshot().unwrap();
            let position = slint::LogicalPosition::new(770., 520.);
            ui.window()
                .dispatch_event(WindowEvent::PointerMoved { position });
            ui.window().dispatch_event(WindowEvent::PointerScrolled {
                position,
                delta_x: 0.,
                delta_y: -1000.,
            });
            capture(&ui, out, &format!("{lang}-create-{state}"));
            if state == "github" {
                capture_github_hosts(&ui, out, lang, "create");
            }
        }
        ui.set_pending(false);
        ui.set_create_error("".into());
        ui.set_page(Page::Detail);
        for (state, on) in [("offline", false), ("unrestricted", true)] {
            render_network(&ui, NetworkSetting::Plain(on), None);
            capture(&ui, out, &format!("{lang}-detail-{state}"));
            render_network(&ui, NetworkSetting::Plain(on), Some(Operation::Start));
            capture(&ui, out, &format!("{lang}-detail-{state}-starting"));
            render_network(&ui, NetworkSetting::Plain(on), Some(Operation::Stop));
            capture(&ui, out, &format!("{lang}-detail-{state}-busy"));
        }
        ui.set_info(model(vec![RowInfo {
            network_known: false,
            network_plain: false,
            network_configured: true,
            network_fields: model(vec![ui
                .global::<Messages>()
                .invoke_credential_destinations("receiver.invalid".into())]),
            ..running(&ui, name)
        }]));
        capture(&ui, out, &format!("{lang}-detail-custom"));
        let mut row = running(&ui, name);
        row.network_known = false;
        row.network_plain = false;
        row.network_configured = true;
        row.destination_editable = true;
        row.network_snapshot = "fixture".into();
        row.destination_draft = super::egress::encode(&vmstudio_domain::egress::EgressSelection {
            destinations: vec![Destination::new("pypi.org", HostMatch::WithSubdomains).unwrap()],
            items: Vec::new(),
        });
        ui.set_info(model(vec![row.clone()]));
        capture(&ui, out, &format!("{lang}-detail-conflict"));
        row.destination_draft = super::egress::encode(&vmstudio_domain::egress::EgressSelection {
            destinations: hosts(1),
            items: vec!["github".into()],
        });
        ui.set_info(model(vec![row.clone()]));
        capture(&ui, out, &format!("{lang}-detail-github"));
        capture_github_hosts(&ui, out, lang, "detail");
        ui.set_info(model(vec![agent_row(&ui, &["claude-code", "codex"])]));
        capture_agent_list(&ui, lang, "detail");
        row.destination_draft = super::egress::encode(&vmstudio_domain::egress::EgressSelection {
            destinations: hosts(2),
            items: Vec::new(),
        });
        ui.set_info(model(vec![row]));
        ui.set_selected(0);
        ui.show().unwrap();
        slint::platform::update_timers_and_animations();
        ui.window().take_snapshot().unwrap();
        let position = slint::LogicalPosition::new(770., 520.);
        ui.window()
            .dispatch_event(WindowEvent::PointerMoved { position });
        ui.window().dispatch_event(WindowEvent::PointerScrolled {
            position,
            delta_x: 0.,
            delta_y: -1000.,
        });
        capture(&ui, out, &format!("{lang}-detail-running"));
    }
}
