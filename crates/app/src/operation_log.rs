use serde::Serialize;
use std::{
    fs::{self, OpenOptions},
    io::{self, Read, Seek, SeekFrom, Write},
    path::PathBuf,
    sync::{Arc, Mutex},
    time::{SystemTime, UNIX_EPOCH},
};
use vmstudio_domain::Operation;

const FILE_LIMIT: u64 = 1_000_000;

// Runtime identifiers are the validated VM name and the canonical probed version.
#[derive(Serialize)]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum Event<'a> {
    Startup {
        version: &'static str,
        smolvm_version: Option<&'a str>,
        journal: &'static str,
    },
    Shutdown,
    UiLanguageUnavailable,
    Terminal {
        result: &'static str,
    },
    Request {
        operation: Operation,
        result: &'static str,
    },
    ChildStart {
        pid: u32,
    },
    ChildFailure {
        stage: &'static str,
    },
    ChildExit {
        exit_code: Option<i32>,
        duration_ms: Option<u64>,
    },
    Timeout {
        elapsed_ms: u64,
    },
    Recovery {
        branch: &'static str,
    },
    Manual {
        action: &'static str,
        confirmed: bool,
        result: &'static str,
    },
    ListFailure {
        kind: &'static str,
    },
}

#[derive(Default)]
struct Status {
    started: bool,
    closed: bool,
    write_failed: bool,
    warning_shown: bool,
}

#[derive(Clone, Default)]
pub struct OperationLog(Option<Arc<Destination>>);

struct Destination {
    codec: &'static dyn vmstudio_domain::backend::BackendCodec,
    app_dir: Option<PathBuf>,
    launch_time: SystemTime,
    status: Mutex<Status>,
}

impl OperationLog {
    pub fn new(
        app_dir: Option<PathBuf>,
        codec: &'static dyn vmstudio_domain::backend::BackendCodec,
    ) -> Self {
        Self(Some(Arc::new(Destination {
            app_dir,
            codec,
            launch_time: SystemTime::now(),
            status: Mutex::default(),
        })))
    }

    pub fn emit(&self, vm: Option<&str>, event: Event) {
        let Some(shared) = &self.0 else { return };
        let mut state = shared.status.lock().unwrap_or_else(|e| e.into_inner());
        if state.closed {
            return;
        }
        match event {
            Event::Startup { .. } if state.started => return,
            Event::Startup { .. } => state.started = true,
            Event::Shutdown => state.closed = true,
            _ => {}
        }
        let level = match &event {
            Event::Timeout { .. } | Event::ChildFailure { .. } | Event::ListFailure { .. } => {
                "warn"
            }
            Event::UiLanguageUnavailable => "warn",
            Event::Request { result, .. } if *result != "issued" => "warn",
            Event::Manual { result, .. } if *result != "success" => "warn",
            Event::Terminal { result } if *result != "opened" => "warn",
            Event::ChildExit {
                exit_code: Some(code),
                ..
            } if *code != 0 => "warn",
            _ => "info",
        };
        #[derive(Serialize)]
        struct Line<'a> {
            ts: String,
            level: &'static str,
            #[serde(skip_serializing_if = "Option::is_none")]
            vm: Option<&'a str>,
            #[serde(flatten)]
            event: Event<'a>,
        }
        let observed = if matches!(event, Event::Startup { .. }) {
            shared.launch_time
        } else {
            SystemTime::now()
        };
        let line = Line {
            ts: utc_timestamp(observed),
            level,
            vm: vm.filter(|name| shared.codec.valid_name(name)),
            event,
        };
        if shared
            .app_dir
            .as_deref()
            .is_none_or(|dir| append(dir, &line).is_err())
        {
            state.write_failed = true;
        }
    }

    pub fn take_warning(&self) -> bool {
        let Some(shared) = &self.0 else { return false };
        let mut state = shared.status.lock().unwrap_or_else(|e| e.into_inner());
        if !state.write_failed || state.warning_shown {
            return false;
        }
        state.warning_shown = true;
        true
    }
}

pub fn utc_timestamp(time: SystemTime) -> String {
    let nanos = match time.duration_since(UNIX_EPOCH) {
        Ok(elapsed) => elapsed.as_nanos() as i128,
        Err(before) => -(before.duration().as_nanos() as i128),
    };
    timestamp_from_nanos(nanos)
}

fn timestamp_from_nanos(nanos: i128) -> String {
    let millis = nanos.div_euclid(1_000_000);
    let daytime = millis.rem_euclid(86_400_000);
    // Count Gregorian 400-year cycles from March 1, year zero. This puts
    // leap day at the end of the year and gives each cycle 146097 days.
    let days = millis.div_euclid(86_400_000) + 719468;
    let era = days.div_euclid(146097);
    let day_of_era = days.rem_euclid(146097);
    let year_of_era =
        (day_of_era - day_of_era / 1460 + day_of_era / 36524 - day_of_era / 146096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let march_month = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * march_month + 2) / 5 + 1;
    let month = if march_month < 10 {
        march_month + 3
    } else {
        march_month - 9
    };
    let year = era * 400 + year_of_era + i128::from(month <= 2);
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}.{:03}Z",
        daytime / 3_600_000,
        daytime / 60_000 % 60,
        daytime / 1_000 % 60,
        daytime % 1_000
    )
}

fn append(app: &std::path::Path, line: &impl Serialize) -> io::Result<()> {
    let mut bytes = serde_json::to_vec(line)?;
    bytes.push(b'\n');
    if bytes.len() as u64 > FILE_LIMIT {
        return Err(io::Error::other("oversized log record"));
    }
    let dir = app.join("logs");
    fs::create_dir_all(&dir)?;
    // Multiple simulated windows can coexist with the live GUI. Never wait on another process.
    let lock = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(app.join("operation-log.lock"))?;
    lock.try_lock()?;
    let path = dir.join("vmstudio.log");
    let open = || {
        OpenOptions::new()
            .create(true)
            .read(true)
            .write(true)
            .truncate(false)
            .open(&path)
    };
    let mut active = open()?;
    let length = complete_lines(&mut active)?;
    if length.saturating_add(bytes.len() as u64) > FILE_LIMIT {
        drop(active);
        for n in (1..=4).rev() {
            let src = if n == 1 {
                path.clone()
            } else {
                dir.join(format!("vmstudio.{}.log", n - 1))
            };
            match fs::rename(src, dir.join(format!("vmstudio.{n}.log"))) {
                Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                other => other?,
            }
        }
        active = open()?;
    }
    active.seek(SeekFrom::End(0))?;
    active.write_all(&bytes)
}

// A process or disk can stop mid-append. Keep every newline-terminated record.
fn complete_lines(file: &mut fs::File) -> io::Result<u64> {
    let mut end = file.metadata()?.len();
    if end == 0 {
        return Ok(0);
    }
    file.seek(SeekFrom::End(-1))?;
    let mut last = [0];
    file.read_exact(&mut last)?;
    if last[0] == b'\n' {
        return Ok(end);
    }
    let mut buf = [0; 4096];
    while end > 0 {
        let count = end.min(buf.len() as u64) as usize;
        end -= count as u64;
        file.seek(SeekFrom::Start(end))?;
        file.read_exact(&mut buf[..count])?;
        if let Some(index) = buf[..count].iter().rposition(|&ch| ch == b'\n') {
            end += index as u64 + 1;
            break;
        }
    }
    file.set_len(end)?;
    Ok(end)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;
    #[test]
    fn fixed_startup_has_a_locale_independent_wire_record() {
        // This layer receives typed events and never reads the display language.
        let path = std::env::temp_dir().join(format!("vmstudio-i18n-log-{}", std::process::id()));
        fs::create_dir(&path).unwrap();
        let log = OperationLog(Some(Arc::new(Destination {
            codec: &vmstudio_backend_smolvm::codec::CODEC,
            app_dir: Some(path.clone()),
            launch_time: UNIX_EPOCH,
            status: Mutex::default(),
        })));
        log.emit(
            Some("vmstudio-i18n"),
            Event::Startup {
                version: "1",
                smolvm_version: Some("1.35.4"),
                journal: "ok",
            },
        );
        let bytes = fs::read(path.join("logs/vmstudio.log")).unwrap();
        fs::remove_dir_all(path).unwrap();
        assert_eq!(bytes, concat!(
            r#"{"ts":"1970-01-01T00:00:00.000Z","level":"info","vm":"vmstudio-i18n","event":"startup","version":"1","smolvm_version":"1.35.4","journal":"ok"}"#,
            "\n"
        ).as_bytes());
    }
    #[test]
    fn utc_boundaries() {
        for (seconds, expected) in [
            (0, "1970-01-01T00:00:00.000Z"),
            (951782400, "2000-02-29T00:00:00.000Z"),
            (951868800, "2000-03-01T00:00:00.000Z"),
            (1609459200, "2021-01-01T00:00:00.000Z"),
            (4107542400, "2100-03-01T00:00:00.000Z"),
        ] {
            assert_eq!(
                utc_timestamp(UNIX_EPOCH + Duration::from_secs(seconds)),
                expected
            );
        }
        assert_eq!(timestamp_from_nanos(-1), "1969-12-31T23:59:59.999Z");
        assert_eq!(
            utc_timestamp(UNIX_EPOCH - Duration::from_nanos(100)),
            "1969-12-31T23:59:59.999Z"
        );
        assert_eq!(
            utc_timestamp(UNIX_EPOCH + Duration::from_millis(1609459199999)),
            "2020-12-31T23:59:59.999Z"
        );
    }
}
