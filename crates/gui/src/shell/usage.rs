use super::*;
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use std::sync::{
    atomic::{AtomicU64, Ordering},
    Arc, Mutex,
};
use vmstudio_backend_smolvm::UsageClient;
use windows_sys::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, IsIconic};

fn foreground(hwnd: isize) -> bool {
    // The window is owned by Slint. The handle is used for observation only.
    unsafe { GetForegroundWindow() as isize == hwnd && IsIconic(hwnd as _) == 0 }
}
use std::{cell::RefCell, rc::Rc, thread::JoinHandle};
pub(super) struct Polling {
    generation: Arc<AtomicU64>,
    job: Rc<RefCell<Option<JoinHandle<()>>>>,
}
impl Drop for Polling {
    fn drop(&mut self) {
        self.generation.fetch_add(1, Ordering::SeqCst);
        if let Some(job) = self.job.take() {
            let _ = job.join();
        }
    }
}
pub(super) fn install(ui: &Shell) -> (Arc<Mutex<Option<UsageClient>>>, Polling) {
    let source: Arc<Mutex<Option<UsageClient>>> = Arc::default();
    let epoch = Arc::new(AtomicU64::new(0));
    let job: Rc<RefCell<Option<JoinHandle<()>>>> = Rc::default();
    let polling = Polling {
        generation: epoch.clone(),
        job: job.clone(),
    };
    let weak = ui.as_weak();
    let selection = epoch.clone();
    ui.on_reset_usage(move || {
        selection.fetch_add(1, Ordering::SeqCst);
        if let Some(ui) = weak.upgrade() {
            ui.set_usage_text("".into());
            ui.set_usage_description("".into());
        }
    });
    let weak = ui.as_weak();
    let available = source.clone();
    ui.on_poll_usage(move || {
        let Some(ui) = weak.upgrade() else { return };
        let handle = ui.window().window_handle();
        let Ok(window) = handle.window_handle() else {
            return;
        };
        let RawWindowHandle::Win32(window) = window.as_raw() else {
            return;
        };
        let hwnd = window.hwnd.get();
        let vm = ui.get_usage_target().to_string();
        if vm.is_empty()
            || !foreground(hwnd)
            || job.borrow().as_ref().is_some_and(|j| !j.is_finished())
        {
            return;
        }
        let generation = epoch.load(Ordering::SeqCst);
        let selection = epoch.clone();
        let simulation = ui.get_simulation();
        let source = available.lock().unwrap().clone();
        let target = ui.as_weak();
        let spawned = std::thread::Builder::new()
            .name("vm-usage".into())
            .spawn(move || {
                let active = || selection.load(Ordering::SeqCst) == generation && foreground(hwnd);
                let sample = if simulation {
                    Some((Some(3.0), 412_000_000, 1024 * 1_048_576))
                } else {
                    source
                        .and_then(|client| client.sample(&vm, active).ok())
                        .map(|s| (s.cpu_percent, s.memory.used_bytes, s.memory.total_bytes))
                };
                if active() {
                    let _ = target.upgrade_in_event_loop(move |ui| {
                        if selection.load(Ordering::SeqCst) == generation
                            && ui.get_usage_target() == vm
                            && foreground(hwnd)
                        {
                            display_sample(&ui, sample);
                        }
                    });
                }
            });
        match spawned {
            Ok(handle) => {
                job.replace(Some(handle));
            }
            Err(_) => {
                ui.set_usage_text(ui.global::<Messages>().invoke_usage_unavailable());
                ui.set_usage_description("".into());
            }
        }
    });
    (source, polling)
}

fn display_sample(ui: &Shell, sample: Option<(Option<f64>, u64, u64)>) {
    let messages = ui.global::<Messages>();
    let Some((cpu, used, total)) = sample else {
        ui.set_usage_text(messages.invoke_usage_unavailable());
        ui.set_usage_description("".into());
        return;
    };
    let percent = cpu.map(|value| format!("{value:.1}"));
    let compact = percent.as_deref().map_or_else(
        || "—".into(),
        |value| format!("{}%", value.strip_suffix(".0").unwrap_or(value)),
    );
    let detail = percent.map_or_else(|| "—".into(), |value| format!("{value} %"));
    ui.set_usage_text(
        messages.invoke_usage_compact(compact.into(), (used / 1_000_000).to_string().into()),
    );
    ui.set_usage_description(messages.invoke_usage_description(
        detail.into(),
        (used / 1_048_576).to_string().into(),
        (total / 1_048_576).to_string().into(),
    ));
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn usage_formats_the_host_cpu_and_guest_memory_in_the_selected_language() {
        let ui = super::super::visual_states::offscreen_shell();
        slint::select_bundled_translation("ja").unwrap();
        for (cpu, compact, detail) in [
            (Some(3.0), "3%", "3.0 %"),
            (Some(12.54), "12.5%", "12.5 %"),
            (Some(151.04), "151%", "151.0 %"),
            (None, "—", "—"),
        ] {
            display_sample(&ui, Some((cpu, 412_000_000, 1024 * 1_048_576)));
            assert_eq!(
                ui.get_usage_text(),
                format!("CPU {compact}　メモリ 412 MB").as_str()
            );
            assert_eq!(
                ui.get_usage_description(),
                format!(
                    "ホスト CPU  {detail}(1 コア = 100 %)\nゲストから見たメモリ  392 / 1024 MiB"
                )
                .as_str()
            );
        }
    }
}
