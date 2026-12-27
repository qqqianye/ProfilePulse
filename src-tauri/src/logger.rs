use crate::config::default_config_dir;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, OnceLock};
use tracing_subscriber::fmt::MakeWriter;
use tracing_subscriber::EnvFilter;

pub const MAX_LOG_FILE_BYTES: u64 = 1024 * 1024; // 1 MB
const TRIM_KEEP_BYTES: usize = 512 * 1024; // Keep newest ~512 KB when trimming

struct LogWriterState {
    path: PathBuf,
    file: Option<File>,
    current_len: u64,
}

impl LogWriterState {
    fn new(path: PathBuf) -> Self {
        let mut state = Self {
            path,
            file: None,
            current_len: 0,
        };
        state.reopen();
        state
    }

    fn reopen(&mut self) {
        self.file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.path)
            .ok();
        self.current_len = self
            .file
            .as_ref()
            .and_then(|f| f.metadata().ok())
            .map(|m| m.len())
            .unwrap_or(0);
    }

    fn ensure_open(&mut self) {
        if self.file.is_none() {
            self.reopen();
        }
    }

    fn trim_if_needed(&mut self, max_bytes: u64, keep_bytes: usize) {
        if self.current_len <= max_bytes {
            return;
        }
        // Close handle before truncating/rewriting on Windows.
        self.file = None;
        enforce_single_log_limit(&self.path, max_bytes, keep_bytes);
        self.reopen();
    }

    fn write_bytes(&mut self, buf: &[u8]) {
        self.ensure_open();
        if let Some(ref mut f) = self.file {
            if f.write_all(buf).is_ok() {
                self.current_len = self.current_len.saturating_add(buf.len() as u64);
            }
        }
        if self.current_len > MAX_LOG_FILE_BYTES {
            self.trim_if_needed(MAX_LOG_FILE_BYTES, TRIM_KEEP_BYTES);
        }
    }

    fn flush(&mut self) {
        if let Some(ref mut f) = self.file {
            let _ = f.flush();
        }
    }
}

static LOG_STATE: OnceLock<Mutex<LogWriterState>> = OnceLock::new();
static INITIALIZED: OnceLock<()> = OnceLock::new();

pub fn default_log_dir() -> PathBuf {
    default_config_dir().join("logs")
}

pub fn default_log_file_path() -> PathBuf {
    default_log_dir().join("profilepulse.log")
}

fn log_state_mutex() -> &'static Mutex<LogWriterState> {
    LOG_STATE.get_or_init(|| {
        let dir = default_log_dir();
        let _ = fs::create_dir_all(&dir);
        Mutex::new(LogWriterState::new(default_log_file_path()))
    })
}

/// Enforce a single log file capped at `max_bytes`.
/// When the file exceeds `max_bytes`, keep only the newest `keep_bytes` starting at a newline.
fn enforce_single_log_limit(path: &Path, max_bytes: u64, keep_bytes: usize) {
    let Ok(meta) = fs::metadata(path) else {
        return;
    };
    if meta.len() <= max_bytes {
        return;
    }

    if let Ok(bytes) = fs::read(path) {
        let keep = keep_bytes.min(bytes.len());
        let start = bytes.len().saturating_sub(keep);
        let tail = &bytes[start..];
        let aligned_tail = match tail.iter().position(|&b| b == b'\n') {
            Some(pos) if pos + 1 < tail.len() => &tail[pos + 1..],
            _ => tail,
        };
        let _ = fs::write(path, aligned_tail);
    } else {
        let _ = fs::write(path, b"");
    }
}

#[derive(Clone, Copy)]
struct FileMakeWriter;

struct LockedFileWriter {
    guard: MutexGuard<'static, LogWriterState>,
}

impl Write for LockedFileWriter {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.guard.write_bytes(buf);
        let _ = io::stderr().write_all(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        self.guard.flush();
        let _ = io::stderr().flush();
        Ok(())
    }
}

impl<'a> MakeWriter<'a> for FileMakeWriter {
    type Writer = LockedFileWriter;

    fn make_writer(&'a self) -> Self::Writer {
        let guard = log_state_mutex()
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        LockedFileWriter { guard }
    }
}

/// Initialize unified structured logging for the entire application.
/// Writes timestamped INFO/WARN/ERROR logs to a single file
/// `%APPDATA%/ProfilePulse/logs/profilepulse.log` capped at 1 MB.
pub fn init_logging() {
    INITIALIZED.get_or_init(|| {
        let dir = default_log_dir();
        let _ = fs::create_dir_all(&dir);
        let path = default_log_file_path();

        // Remove any legacy backup file so at most 1 log file is ever retained.
        let _ = fs::remove_file(dir.join("profilepulse.prev.log"));
        enforce_single_log_limit(&path, MAX_LOG_FILE_BYTES, TRIM_KEEP_BYTES);

        let _ = LOG_STATE.set(Mutex::new(LogWriterState::new(path)));

        let filter = EnvFilter::try_from_default_env()
            .unwrap_or_else(|_| EnvFilter::new("profilepulse_lib=info,profilepulse=info,warn"));

        let _ = tracing_subscriber::fmt()
            .with_env_filter(filter)
            .with_ansi(false)
            .with_target(true)
            .with_writer(FileMakeWriter)
            .try_init();
    });
}

/// Export the current application log file to a user-selected path.
pub fn export_logs_to_path(dest: &Path) -> Result<u64, String> {
    let mut state = log_state_mutex()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    state.flush();
    if state.current_len > MAX_LOG_FILE_BYTES {
        state.trim_if_needed(MAX_LOG_FILE_BYTES, TRIM_KEEP_BYTES);
    }

    let src = state.path.clone();
    if !src.exists() {
        if let Some(parent) = dest.parent() {
            let _ = fs::create_dir_all(parent);
        }
        fs::write(dest, b"").map_err(|e| format!("无法写入目标日志文件: {e}"))?;
        return Ok(0);
    }
    if let Some(parent) = dest.parent() {
        let _ = fs::create_dir_all(parent);
    }
    fs::copy(&src, dest).map_err(|e| format!("导出日志失败: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn single_log_file_trims_when_exceeding_limit() {
        let tmp = std::env::temp_dir().join(format!(
            "profilepulse_log_test_{}.log",
            std::process::id()
        ));
        let mut content = String::new();
        for i in 0..2000 {
            content.push_str(&format!("line-{i:04}: sample log payload\n"));
        }
        fs::write(&tmp, content.as_bytes()).unwrap();
        assert!(fs::metadata(&tmp).unwrap().len() > 10_000);

        enforce_single_log_limit(&tmp, 10_000, 4_000);
        let trimmed = fs::read_to_string(&tmp).unwrap();
        assert!(trimmed.len() <= 4_000);
        assert!(trimmed.contains("line-1999"));
        assert!(!trimmed.contains("line-0000"));

        let _ = fs::remove_file(&tmp);
    }

    #[test]
    fn persistent_log_writer_tracks_length_and_trims_on_threshold() {
        let tmp = std::env::temp_dir().join(format!(
            "profilepulse_log_state_test_{}.log",
            std::process::id()
        ));
        let _ = fs::remove_file(&tmp);
        let mut state = LogWriterState::new(tmp.clone());
        for i in 0..500 {
            let line = format!("entry-{i:04}: persistent writer payload\n");
            if let Some(ref mut f) = state.file {
                f.write_all(line.as_bytes()).unwrap();
                state.current_len += line.len() as u64;
            }
        }
        assert!(state.current_len > 10_000);
        state.trim_if_needed(10_000, 4_000);
        assert!(state.current_len <= 4_000);
        assert!(state.file.is_some());
        let _ = fs::remove_file(&tmp);
    }
}
