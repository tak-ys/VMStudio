use i_slint_backend_testing::ElementHandle;
use slint::{
    platform::{update_timers_and_animations, PointerEventButton, WindowEvent},
    ComponentHandle, Image, LogicalPosition, LogicalSize, ModelRc, Rgba8Pixel, SharedPixelBuffer,
    VecModel,
};
use std::{error::Error, io::Write, path::Path, thread};

slint::include_modules!();

type Result<T> = std::result::Result<T, Box<dyn Error>>;

struct Bitmap {
    width: u32,
    height: u32,
    rgba: Vec<u8>,
}

struct Captures {
    label: String,
    cells: Vec<Option<Bitmap>>,
}

impl Captures {
    fn into_group(self) -> Group {
        let cells = STATES
            .iter()
            .zip(self.cells)
            .map(|((_, label), bitmap)| {
                let available = bitmap.is_some();
                let picture = bitmap.map_or_else(Image::default, |b| {
                    Image::from_rgba8(SharedPixelBuffer::<Rgba8Pixel>::clone_from_slice(
                        &b.rgba, b.width, b.height,
                    ))
                });
                Cell {
                    label: (*label).into(),
                    available,
                    picture,
                }
            })
            .collect();
        Group {
            label: self.label.into(),
            cells: model(cells),
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
enum State {
    Normal,
    Hover,
    Pressed,
    Disabled,
    Focus,
    Error,
}
use State::*;

const STATES: [(State, &str); 6] = [
    (Normal, "通常"),
    (Hover, "ホバー"),
    (Pressed, "押下"),
    (Disabled, "無効"),
    (Focus, "フォーカス"),
    (Error, "エラー"),
];

fn model<T: Clone + 'static>(values: Vec<T>) -> ModelRc<T> {
    ModelRc::new(VecModel::from(values))
}

fn settle() {
    update_timers_and_animations();
    i_slint_backend_testing::testing_backend::mock_elapsed_time(220);
    update_timers_and_animations();
}

fn show(w: &impl ComponentHandle, width: f32, height: f32) -> Result<()> {
    w.show()?;
    w.window().set_size(LogicalSize::new(width, height));
    w.window()
        .dispatch_event(WindowEvent::WindowActiveChanged(true));
    settle();
    Ok(())
}

fn by_id(w: &impl ComponentHandle, id: &str) -> Result<ElementHandle> {
    ElementHandle::find_by_element_id(w, id)
        .next()
        .ok_or_else(|| format!("Missing gallery element {id}").into())
}

fn by_label(w: &impl ComponentHandle, label: &str) -> Result<ElementHandle> {
    ElementHandle::find_by_accessible_label(w, label)
        .find(|elem| elem.size().width > 0.)
        .ok_or_else(|| format!("Missing gallery control {label}").into())
}

fn crop(w: &impl ComponentHandle, region: &ElementHandle) -> Result<Bitmap> {
    let pixels = w.window().take_snapshot()?;
    let scale = w.window().scale_factor();
    let pos = region.absolute_position();
    let size = region.size();
    let left = ((pos.x * scale).floor() as u32).saturating_sub(2);
    let top = ((pos.y * scale).floor() as u32).saturating_sub(2);
    let right = (((pos.x + size.width) * scale).ceil() as u32 + 2).min(pixels.width());
    let bottom = (((pos.y + size.height) * scale).ceil() as u32 + 2).min(pixels.height());
    if left >= right || top >= bottom || size.width <= 0. || size.height <= 0. {
        return Err(format!("Empty gallery crop at {pos:?} with {size:?}").into());
    }
    let width = right - left;
    let mut result = SharedPixelBuffer::<Rgba8Pixel>::new(width, bottom - top);
    let stride = pixels.width() as usize;
    for (line, out) in (top..bottom).zip(result.make_mut_slice().chunks_mut(width as usize)) {
        let from = line as usize * stride + left as usize;
        out.copy_from_slice(&pixels.as_slice()[from..from + width as usize]);
    }
    Ok(Bitmap {
        width,
        height: bottom - top,
        rgba: result.as_bytes().to_vec(),
    })
}

fn capture(
    w: &impl ComponentHandle,
    region: ElementHandle,
    target: &ElementHandle,
    state: State,
) -> Result<Bitmap> {
    let origin = target.absolute_position();
    let size = target.size();
    let position = LogicalPosition::new(origin.x + size.width / 2., origin.y + size.height / 2.);
    let window = w.window();
    let button = PointerEventButton::Left;
    if matches!(state, Hover | Pressed) {
        window.dispatch_event(WindowEvent::PointerMoved { position });
        if state == Pressed {
            window.dispatch_event(WindowEvent::PointerPressed { position, button });
        }
    }
    settle();
    let result = crop(w, &region);
    if state == Pressed {
        // Release outside the control to avoid activating it between samples.
        let outside = LogicalPosition::new(-10., -10.);
        window.dispatch_event(WindowEvent::PointerMoved { position: outside });
        window.dispatch_event(WindowEvent::PointerReleased {
            position: outside,
            button,
        });
    }
    window.dispatch_event(WindowEvent::PointerExited);
    result
}

fn group(
    name: &str,
    supported: &[State],
    mut render: impl FnMut(State) -> Result<Bitmap>,
) -> Result<Captures> {
    let cells = STATES
        .iter()
        .map(|(state, _)| {
            if supported.contains(state) {
                render(*state).map(Some)
            } else {
                Ok(None)
            }
        })
        .collect::<Result<Vec<_>>>()?;
    Ok(Captures {
        label: name.to_owned(),
        cells,
    })
}

fn add_samples(groups: &mut Vec<Captures>) -> Result<()> {
    let w = Samples::new()?;
    crate::language::select();
    show(&w, 540., 560.)?;
    let interactive = &[Normal, Hover, Pressed, Disabled, Focus][..];
    for (name, id, supported) in [
        ("主ボタン", "primary", interactive),
        ("副ボタン", "secondary", interactive),
        ("削除ボタン", "destructive", interactive),
        ("アイコンボタン", "icon", interactive),
        ("切り替え", "network", interactive),
        ("ナビゲーション項目", "navigation", interactive),
        ("InfoBar・エラー", "error-bar", interactive),
        ("InfoBar・警告", "warning-bar", interactive),
        (
            "チェックポイント行",
            "checkpoint",
            &[Normal, Hover, Pressed, Disabled, Focus, Error],
        ),
    ] {
        groups.push(group(name, supported, |state| {
            w.set_unavailable(state == Disabled);
            w.set_checkpoints(model(vec![CheckpointRow {
                name: "作業前".into(),
                source: "vmstudio-demo".into(),
                local_summary: "45.7 MB".into(),
                origin: "元の VM: vmstudio-demo".into(),
                condition: if state == Error {
                    "確認できません"
                } else {
                    ""
                }
                .into(),
                restore: !matches!(state, Disabled | Error),
                rename: state != Disabled,
                remove: state != Disabled,
                ..Default::default()
            }]));
            // Move previous focus out of the component being recorded.
            w.invoke_focus_example(
                if id == "primary" {
                    "secondary"
                } else {
                    "primary"
                }
                .into(),
            );
            if state == Focus {
                w.invoke_focus_example(id.into());
            }
            settle();
            let elem = by_id(&w, &format!("Samples::{id}"))?;
            let action = match id {
                "checkpoint" => Some("この時点から新しい VM を作成"),
                "error-bar" => Some("再試行"),
                "warning-bar" => Some("通知を閉じる"),
                _ => None,
            };
            let hit = if let Some(label) = action {
                elem.query_descendants()
                    .match_accessible_label(label)
                    .find_first()
                    .ok_or_else(|| format!("{id}: missing {label}"))?
            } else {
                elem.clone()
            };
            if state == Focus && id == "checkpoint" {
                w.invoke_focus_example("navigation".into());
                let tab: slint::SharedString = slint::platform::Key::Tab.into();
                w.window()
                    .dispatch_event(WindowEvent::KeyPressed { text: tab.clone() });
                w.window()
                    .dispatch_event(WindowEvent::KeyReleased { text: tab });
            } else if state == Focus && action.is_some() {
                hit.mock_single_click(PointerEventButton::Left);
                w.window().dispatch_event(WindowEvent::PointerExited);
            }
            capture(&w, elem, &hit, state)
        })?);
    }
    w.hide()?;
    Ok(())
}

fn add_screen_parts(groups: &mut Vec<Captures>) -> Result<()> {
    let shell = Shell::new()?;
    shell.set_simulation(true);
    shell.set_list_readiness(ListReadiness::Ready);
    show(&shell, 860., 520.)?;
    groups.push(group(
        "VM 行",
        &[Normal, Hover, Pressed, Disabled, Focus, Error],
        |state| {
            shell.set_modal_open(state == Disabled);
            shell.set_selected(if state == Focus { 0 } else { 1 });
            if state == Focus {
                shell.invoke_focus_list();
            }
            let sample = RowInfo {
                name: "vmstudio-demo".into(),
                status: if state == Error {
                    "状態不明"
                } else {
                    "停止中"
                }
                .into(),
                cpu: "1 vCPU".into(),
                memory: "512 MiB".into(),
                tone: if state == Error {
                    StatusTone::Unknown
                } else {
                    StatusTone::Stopped
                },
                start: state != Error,
                ..Default::default()
            };
            shell.set_info(model(vec![
                sample.clone(),
                RowInfo {
                    name: "vmstudio-other".into(),
                    ..sample
                },
            ]));
            settle();
            let row = ElementHandle::find_by_element_type_name(&shell, "VmRow")
                .next()
                .ok_or("Missing product VM row")?;
            capture(&shell, row.clone(), &row, state)
        },
    )?);
    shell.set_modal_open(false);
    groups.push(group("構成カード", &[Normal], |_| {
        let card = ElementHandle::find_by_element_type_name(&shell, "Field")
            .next()
            .ok_or("Missing product configuration card")?;
        crop(&shell, &card)
    })?);
    shell.set_page(Page::CreateBlank);
    shell.on_validate(|draft, _| Issues {
        name: if draft.name.contains(' ') {
            "有効な VM 名を入力してください。".into()
        } else {
            Default::default()
        },
        ..Default::default()
    });
    groups.push(group(
        "見出し付き入力欄",
        &[Normal, Hover, Pressed, Disabled, Focus, Error],
        |state| {
            shell.set_modal_open(state == Disabled);
            shell.set_draft(Draft {
                name: if state == Error {
                    "invalid name"
                } else {
                    "vmstudio-demo"
                }
                .into(),
                cpu: "1".into(),
                memory: "512".into(),
                ..Default::default()
            });
            shell.set_edited_fields(EditedFields {
                name: state == Error,
                ..Default::default()
            });
            shell.invoke_focus_list();
            settle();
            let field = ElementHandle::find_by_element_type_name(&shell, "FormRow")
                .find(|c| {
                    c.query_descendants()
                        .match_id("Shell::create-name")
                        .find_first()
                        .is_some()
                })
                .ok_or("Missing product name field")?;
            let edit = by_id(&shell, "Shell::create-name")?;
            if state != Disabled {
                by_label(&shell, "CPU")?.mock_single_click(PointerEventButton::Left);
                shell.window().dispatch_event(WindowEvent::PointerExited);
            }
            if state == Focus {
                edit.mock_single_click(PointerEventButton::Left);
                shell.window().dispatch_event(WindowEvent::PointerExited);
            }
            capture(&shell, field, &edit, state)
        },
    )?);
    shell.hide()?;

    let settings = SampleSettings::new()?;
    settings.set_templates(model(vec![TemplateRow {
        label: "開発用".into(),
        usable: true,
        ..Default::default()
    }]));
    show(&settings, 540., 440.)?;
    groups.push(group(
        "テンプレート行",
        &[Normal, Hover, Pressed, Disabled, Focus],
        |state| {
            settings.set_interactive(state != Disabled);
            settings.set_chosen(if state == Focus { 0 } else { -1 });
            settle();
            let row = by_label(&settings, "開発用")?;
            if state == Focus {
                // Clicking selects and focuses the real settings button.
                row.mock_single_click(PointerEventButton::Left);
                settings.window().dispatch_event(WindowEvent::PointerExited);
            }
            capture(&settings, row.clone(), &row, state)
        },
    )?);
    settings.hide()?;
    Ok(())
}

pub fn run() -> Result<()> {
    let check = std::env::args_os().nth(1).is_some_and(|s| s == "--check");
    // Slint platforms are thread-local. Render the samples with a mock clock on a
    // separate thread so the user sees only the gallery, never its source windows.
    let rows = thread::spawn(|| -> std::result::Result<_, String> {
        let render = || -> Result<_> {
            use i_slint_backend_testing::{TestingBackend, TestingBackendOptions};
            slint::platform::set_platform(Box::new(TestingBackend::new(TestingBackendOptions {
                mock_time: true,
                threading: false,
                renderer_name: Some("software".into()),
            })))?;
            let mut groups = Vec::new();
            add_samples(&mut groups)?;
            add_screen_parts(&mut groups)?;
            Ok(groups)
        };
        render().map_err(|e| e.to_string())
    })
    .join()
    .map_err(|_| "Gallery renderer failed")??;
    slint::BackendSelector::new()
        .backend_name("winit".into())
        .renderer_name("software".into())
        .select()?;
    let gallery = Gallery::new()?;
    crate::language::select();
    gallery.set_groups(model(rows.into_iter().map(Captures::into_group).collect()));
    let detail = Detail::new()?;
    let preview = detail.clone_strong();
    gallery.on_inspect(move |name, image| {
        let size = image.size();
        preview.set_heading(name);
        preview.set_picture(image);
        if preview.show().is_ok() {
            preview.window().set_size(LogicalSize::new(
                (size.width + 24).max(200) as f32,
                (size.height + 24).max(80) as f32,
            ));
        }
    });
    if check {
        gallery.show()?;
        gallery.window().set_size(LogicalSize::new(1140., 780.));
        update_timers_and_animations();
        let mut page = 0usize;
        let target = std::env::args_os().nth(2);
        loop {
            update_timers_and_animations();
            let frame = gallery.window().take_snapshot()?;
            if let Some(dest) = &target {
                let file =
                    std::fs::File::create_new(Path::new(dest).join(format!("gallery-{page}.ppm")))?;
                let mut out = std::io::BufWriter::new(file);
                writeln!(out, "P6\n{} {}\n255", frame.width(), frame.height())?;
                for p in frame.as_slice() {
                    out.write_all(&[p.r, p.g, p.b])?;
                }
                out.flush()?;
            }
            let page_height = gallery.get_page_height();
            let end = (gallery.get_content_height() - page_height).max(0.);
            if page_height <= 0. || page_height * page as f32 >= end {
                break;
            }
            page += 1;
            gallery.set_scroll_y(-(page_height * page as f32).min(end));
        }
        use slint::Model;
        let row = gallery
            .get_groups()
            .row_data(0)
            .ok_or("Missing primary button group")?;
        let cell = row.cells.row_data(0).ok_or("Missing normal state")?;
        gallery.invoke_inspect(row.label.clone(), cell.picture);
        if !detail.window().is_visible() || detail.get_heading() != row.label {
            return Err("Original-size sample did not open".into());
        }
        detail.hide()?;
        gallery.hide()?;
    } else {
        gallery.run()?;
    }
    Ok(())
}
