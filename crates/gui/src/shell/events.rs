use super::*;
use crate::event_reads::{Reads, Ticket};
use std::{
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc, Mutex,
    },
    thread::JoinHandle,
};
use vmstudio_backend_smolvm::{
    events::{Event, ReadError},
    UsageClient,
};

struct Reader {
    #[cfg(test)]
    simulated: Mutex<Option<Vec<Ticket>>>,
    reads: Mutex<Reads>,
    selected: Arc<AtomicU64>,
    active: Arc<AtomicU64>,
    displayed: Arc<AtomicU64>,
    source: Arc<Mutex<Option<UsageClient>>>,
    running: Mutex<Option<JoinHandle<()>>>,
}

pub(super) struct Guard(Arc<Reader>);
impl Drop for Guard {
    fn drop(&mut self) {
        self.0.selected.store(0, Ordering::SeqCst);
        if let Some(job) = self.0.running.lock().unwrap().take() {
            let _ = job.join();
        }
    }
}

pub(super) fn install(
    ui: &Shell,
    source: Arc<Mutex<Option<UsageClient>>>,
    active: Arc<AtomicU64>,
    displayed: Arc<AtomicU64>,
) -> Guard {
    let reader = Arc::new(Reader {
        #[cfg(test)]
        simulated: Mutex::default(),
        reads: Mutex::default(),
        selected: Arc::default(),
        active,
        displayed,
        source,
        running: Mutex::default(),
    });
    let weak = ui.as_weak();
    let state = reader.clone();
    ui.on_request_events(move |refresh| {
        if let Some(ui) = weak.upgrade() {
            state.request(&ui, refresh);
        }
    });
    let weak = ui.as_weak();
    ui.global::<EventView>().on_refresh(move || {
        if let Some(ui) = weak.upgrade() {
            ui.invoke_request_events(true);
        }
    });
    Guard(reader)
}

fn clear(ui: &Shell) {
    ui.global::<EventView>().set_rows(Default::default());
    ui.global::<EventView>().set_error("".into());
    ui.global::<EventView>().set_loaded(false);
}

impl Reader {
    fn request(self: &Arc<Self>, ui: &Shell, refresh: bool) {
        let generation = self.displayed.load(Ordering::SeqCst);
        let vm = ui.get_event_target();
        let mut reads = self.reads.lock().unwrap();
        let previous = reads.current.clone();
        let start = reads.select(generation, &vm, refresh);
        if reads.current == previous {
            return;
        }
        if !refresh
            || previous
                .as_ref()
                .is_none_or(|t| t.vm != vm.as_str() || t.generation != generation)
        {
            clear(ui);
        }
        self.selected.store(
            reads.current.as_ref().map_or(0, |t| t.request),
            Ordering::SeqCst,
        );
        ui.global::<EventView>().set_busy(reads.current.is_some());
        ui.global::<EventView>().set_error("".into());
        drop(reads);
        if let Some(ticket) = start {
            self.start(ui, ticket);
        }
    }
    fn start(self: &Arc<Self>, ui: &Shell, ticket: Ticket) {
        #[cfg(test)]
        if let Some(calls) = self.simulated.lock().unwrap().as_mut() {
            calls.push(ticket);
            return;
        }
        let backend = self.source.lock().unwrap().clone();
        let simulation = ui.get_simulation();
        let current = self.selected.clone();
        let generation = self.active.clone();
        let target = ui.as_weak();
        let request = ticket.clone();
        let reader = self.clone();
        let spawn = std::thread::Builder::new()
            .name("denied-events".into())
            .spawn(move || {
                let active = || {
                    current.load(Ordering::SeqCst) == request.request
                        && generation.load(Ordering::SeqCst) == request.generation
                };
                let result = if simulation {
                    Ok(vec![])
                } else {
                    backend
                        .ok_or(ReadError::Process)
                        .and_then(|b| b.denied_events(&request.vm, active))
                };
                let _ = target.upgrade_in_event_loop(move |ui| {
                    reader.finish(&ui, request, result);
                });
            });
        match spawn {
            Ok(job) => {
                self.running.lock().unwrap().replace(job);
            }
            Err(_) => {
                self.finish(ui, ticket, Err(ReadError::Process));
            }
        }
    }

    fn finish(self: &Arc<Self>, ui: &Shell, ticket: Ticket, result: Result<Vec<Event>, ReadError>) {
        let (usable, next) = self.reads.lock().unwrap().complete(&ticket);
        if usable
            && self.active.load(Ordering::SeqCst) == ticket.generation
            && ui.get_event_target().as_str() == ticket.vm
        {
            show(ui, result);
        }
        if let Some(next) = next {
            self.start(ui, next);
        }
    }
}

fn show(ui: &Shell, result: Result<Vec<Event>, ReadError>) {
    clear(ui);
    ui.global::<EventView>().set_busy(false);
    let text = ui.global::<Messages>();
    let rows = match result {
        Ok(events) => events,
        Err(error) => {
            ui.global::<EventView>().set_error(match error {
                ReadError::Timeout => text.invoke_event_timeout(),
                ReadError::Process => text.invoke_event_process(),
                ReadError::Exit(code) => {
                    text.invoke_exit_code(text.invoke_operation(), code.to_string().into())
                }
                ReadError::Truncated => text.invoke_event_truncated(),
                ReadError::Invalid => text.invoke_event_invalid(),
            });
            return;
        }
    };
    let rows: Vec<_> = rows
        .into_iter()
        .map(|event| {
            let time = if event.timestamp.is_empty() {
                text.invoke_event_no_time()
            } else {
                local_time(&event.timestamp)
                    .unwrap_or_else(|| visible(&event.timestamp))
                    .into()
            };
            let operation = match event.operation.as_str() {
                "resolve" => text.invoke_event_resolve(),
                "connect" => text.invoke_event_connect(),
                "sendto" => text.invoke_event_sendto(),
                _ => visible(&event.operation).into(),
            };
            EventRow {
                time,
                operation,
                dest: visible(&event.dest).into(),
            }
        })
        .collect();
    ui.global::<EventView>()
        .set_rows(ModelRc::new(VecModel::from(rows)));
    ui.global::<EventView>().set_loaded(true);
}

// Guest-controlled text must not inject lines or change the visual order.
fn visible(raw: &str) -> String {
    use std::fmt::Write;
    let mut out = String::with_capacity(raw.len());
    for c in raw.chars() {
        if c.is_control()
            || matches!(c, '\u{061c}' | '\u{200e}' | '\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
        {
            write!(out, "\\u{{{:04X}}}", c as u32).unwrap();
        } else {
            out.push(c);
        }
    }
    out
}

fn local_time(utc: &str) -> Option<String> {
    let stamp = utc.strip_suffix('Z')?;
    let seconds = match stamp.split_once('.') {
        Some((s, fraction))
            if !fraction.is_empty() && fraction.bytes().all(|b| b.is_ascii_digit()) =>
        {
            s
        }
        Some(_) => return None,
        None => stamp,
    };
    if !seconds.is_ascii() || seconds.len() != 19 {
        return None;
    }
    let minute = super::checkpoints::local_timestamp(&format!("{seconds}.000Z"))?;
    Some(format!("{minute}:{}", &seconds[17..]))
}

#[cfg(test)]
mod tests {
    use super::*;
    use slint::Model;
    use vmstudio_backend_smolvm::Machine;

    fn select(ui: &Shell, key: &str) {
        let cases: serde_json::Value = serde_json::from_str(include_str!(
            "../../../../contracts/smolvm/1.46.5/network.json"
        ))
        .unwrap();
        let mut raw = cases[if key == "missing" { "exact" } else { key }]["status"].clone();
        if key == "missing" {
            raw.as_object_mut().unwrap().remove("network");
        }
        let machine: Machine = serde_json::from_value(raw).unwrap();
        let name = machine.name.clone();
        let row = vmstudio_app::controller::VmRow {
            name: name.clone(),
            state: machine.display(),
            details: machine.into_details(),
            network_editable: false,
            children: vec![],
            lineage_complete: true,
            processing: None,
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
            &name,
        );
    }

    fn records() -> Vec<Event> {
        serde_json::from_str::<Vec<Event>>(include_str!(
            "../../../../contracts/smolvm/1.46.5/egress-denied.json"
        ))
        .unwrap()
        .into_iter()
        .rev()
        .collect()
    }

    #[test]
    fn only_restricted_overviews_read_events_and_never_change_destinations() {
        let ui = super::super::visual_states::offscreen_shell();
        ui.set_page(Page::Detail);
        for key in [
            "unrestricted",
            "off",
            "offRestart",
            "privateAfterRemoval",
            "missing",
            "exact",
            "suffix",
            "two",
        ] {
            select(&ui, key);
            assert_eq!(
                !ui.get_event_target().is_empty(),
                matches!(key, "exact" | "suffix" | "two"),
                "{key}"
            );
        }
        ui.set_detail_tab(DetailTab::Checkpoints);
        assert!(ui.get_event_target().is_empty());
        ui.set_detail_tab(DetailTab::Overview);
        select(&ui, "exact");
        let before = ui.get_info().row_data(0).unwrap().destination_draft;
        let active = Arc::new(AtomicU64::new(1));
        let displayed = Arc::new(AtomicU64::new(1));
        let guard = install(&ui, Default::default(), active.clone(), displayed.clone());
        let fake = &guard.0;
        // Drive the same callbacks with a delayed, read-only test transport.
        fake.simulated.lock().unwrap().replace(vec![]);
        let view = ui.global::<EventView>();
        let calls = || fake.simulated.lock().unwrap().as_ref().unwrap().clone();
        ui.invoke_request_events(false);
        assert!(view.get_busy());
        view.invoke_refresh();
        ui.invoke_request_events(false);
        assert_eq!(calls().len(), 1);
        fake.finish(&ui, calls()[0].clone(), Ok(records()));
        assert!(view.get_loaded());
        assert_eq!(view.get_rows().row_count(), 4);
        assert_eq!(ui.get_info().row_data(0).unwrap().destination_draft, before);
        view.invoke_refresh();
        assert!(view.get_busy());
        assert_eq!(view.get_rows().row_count(), 4);
        select(&ui, "suffix");
        ui.invoke_request_events(false);
        assert_eq!(view.get_rows().row_count(), 0);
        assert_eq!(calls().len(), 2);
        fake.finish(&ui, calls()[1].clone(), Ok(records()));
        assert_eq!(calls().len(), 3);
        assert_eq!(view.get_rows().row_count(), 0);
        active.store(2, Ordering::SeqCst);
        fake.finish(&ui, calls()[2].clone(), Ok(records()));
        assert!(!view.get_loaded());
        displayed.store(2, Ordering::SeqCst);
        ui.invoke_request_events(false);
        assert_eq!(calls().len(), 4);
        select(&ui, "off");
        ui.invoke_request_events(false);
        fake.finish(&ui, calls()[3].clone(), Ok(records()));
        assert_eq!(view.get_rows().row_count(), 0);
        assert!(!view.get_busy());
        assert!(!view.get_loaded());
    }

    #[test]
    fn guest_text_cannot_inject_lines_or_override_direction() {
        let ui = super::super::visual_states::offscreen_shell();
        let raw = "例え.テスト\n\t\r\0\u{0085}\u{202e}";
        let escaped = r"例え.テスト\u{000A}\u{0009}\u{000D}\u{0000}\u{0085}\u{202E}";
        show(
            &ui,
            Ok(vec![Event {
                timestamp: format!("2026-12-30T13:04:50.{raw}Z"),
                operation: raw.into(),
                dest: raw.into(),
            }]),
        );
        let row = ui.global::<EventView>().get_rows().row_data(0).unwrap();
        assert_eq!(row.dest, escaped);
        assert_eq!(row.operation, escaped);
        assert_eq!(row.time, format!("2026-12-30T13:04:50.{escaped}Z").as_str());
        for c in ['\u{061c}', '\u{200e}', '\u{200f}']
            .into_iter()
            .chain('\u{2028}'..='\u{202e}')
            .chain('\u{2066}'..='\u{2069}')
        {
            assert_eq!(visible(&c.to_string()), format!("\\u{{{:04X}}}", c as u32));
        }
    }

    #[test]
    fn empty_events_are_distinct_from_failures_in_both_languages() {
        let ui = super::super::visual_states::offscreen_shell();
        let view = ui.global::<EventView>();
        let cases: serde_json::Value = serde_json::from_str(include_str!(
            "../../../../contracts/smolvm/1.46.5/egress-cases.json"
        ))
        .unwrap();
        for (lang, missing, dns, tcp, udp) in [
            ("ja", "時刻なし", "名前の問い合わせ", "TCP 接続", "UDP 送信"),
            (
                "",
                "No timestamp",
                "DNS lookup",
                "TCP connection",
                "UDP send",
            ),
        ] {
            slint::select_bundled_translation(lang).unwrap();
            let events: Vec<Event> = serde_json::from_value(cases["mixed"].clone()).unwrap();
            show(&ui, Ok(events.into_iter().rev().collect()));
            let rows = view.get_rows();
            assert_eq!(rows.row_data(0).unwrap().operation, tcp);
            assert_eq!(rows.row_data(1).unwrap().operation, "other");
            assert_eq!(rows.row_data(2).unwrap().time, missing);
            assert_eq!(rows.row_data(2).unwrap().operation, udp);
            assert_eq!(rows.row_data(3).unwrap().operation, dns);
            assert_eq!(rows.row_data(3).unwrap().dest, "pypi.org");
            assert_eq!(
                rows.row_data(3).unwrap().time,
                local_time("2026-12-30T13:04:50Z").unwrap().as_str()
            );
            for error in [
                ReadError::Exit(1),
                ReadError::Process,
                ReadError::Invalid,
                ReadError::Truncated,
                ReadError::Timeout,
            ] {
                show(&ui, Ok(records()));
                show(&ui, Err(error));
                assert!(!view.get_error().is_empty());
                assert_eq!(view.get_rows().row_count(), 0);
                assert!(!view.get_loaded());
                assert!(!view.get_busy());
            }
            show(&ui, Ok(vec![]));
            assert!(view.get_error().is_empty());
            assert!(view.get_loaded());
            assert_eq!(view.get_rows().row_count(), 0);
        }
    }

    #[test]
    #[ignore = "writes the denied connection states to an explicitly supplied directory"]
    fn capture_denied_connections() {
        use slint::platform::WindowEvent;
        let out = std::path::PathBuf::from(std::env::var_os("VMSTUDIO_SCREEN_DIR").unwrap());
        let ui = super::super::visual_states::offscreen_shell();
        ui.set_page(Page::Detail);
        ui.set_list_readiness(ListReadiness::Ready);
        for (lang, code) in [("ja", "ja"), ("en", "")] {
            slint::select_bundled_translation(code).unwrap();
            select(&ui, "exact");
            for state in ["loading", "empty", "error", "ready", "refresh", "many"] {
                match state {
                    "loading" => {
                        clear(&ui);
                        ui.global::<EventView>().set_busy(true);
                    }
                    "empty" => show(&ui, Ok(vec![])),
                    "error" => show(&ui, Err(ReadError::Timeout)),
                    "refresh" => ui.global::<EventView>().set_busy(true),
                    "many" => show(
                        &ui,
                        Ok((0..50)
                            .map(|i| Event {
                                operation: "resolve".into(),
                                timestamp: String::new(),
                                dest: format!("service-{i}.example"),
                            })
                            .collect()),
                    ),
                    _ => show(&ui, Ok(records())),
                }
                let mut sizes = vec![(&out, (960., 600.))];
                let compact =
                    std::env::var_os("VMSTUDIO_SCREEN_MIN_DIR").map(std::path::PathBuf::from);
                if let Some(path) = compact.as_ref() {
                    std::fs::create_dir_all(path).unwrap();
                    sizes.push((path, (730., 480.)));
                }
                for (path, (w, h)) in sizes {
                    ui.show().unwrap();
                    ui.window().set_size(slint::LogicalSize::new(w, h));
                    slint::platform::update_timers_and_animations();
                    ui.window().take_snapshot().unwrap();
                    let position = slint::LogicalPosition::new(w - 100., h - 80.);
                    ui.window()
                        .dispatch_event(WindowEvent::PointerMoved { position });
                    ui.window().dispatch_event(WindowEvent::PointerScrolled {
                        position,
                        delta_x: 0.,
                        delta_y: -10000.,
                    });
                    super::super::visual_states::capture_at_size(
                        &ui,
                        path,
                        &format!("{lang}-egress-{state}"),
                        (w, h),
                    );
                }
            }
        }
    }
}
