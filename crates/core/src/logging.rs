//! Brief, bounded structured logging for Vellum (`%LOCALAPPDATA%\Vellum\logs\vellum.log`)
//! plus a panic hook so crashes always leave a concise diagnostic line.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};

use tracing_subscriber::fmt::MakeWriter;

const MAX_LOG_BYTES: u64 = 2 * 1024 * 1024;

static LOG_INIT: OnceLock<Option<PathBuf>> = OnceLock::new();

/// Returns `%LOCALAPPDATA%\Vellum\logs\vellum.log`.
pub fn default_log_path() -> Option<PathBuf> {
    let base = std::env::var_os("LOCALAPPDATA")?;
    Some(PathBuf::from(base).join("Vellum").join("logs").join("vellum.log"))
}

struct SharedFileWriter {
    file: Mutex<File>,
}

impl Write for &SharedFileWriter {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let mut guard = self.file.lock().unwrap_or_else(|e| e.into_inner());
        guard.write(buf)
    }

    fn flush(&mut self) -> io::Result<()> {
        let mut guard = self.file.lock().unwrap_or_else(|e| e.into_inner());
        guard.flush()
    }
}

struct LogMakeWriter(std::sync::Arc<SharedFileWriter>);

impl<'a> MakeWriter<'a> for LogMakeWriter {
    type Writer = LogWriter<'a>;

    fn make_writer(&'a self) -> Self::Writer {
        LogWriter(&self.0)
    }
}

struct LogWriter<'a>(&'a SharedFileWriter);

impl Write for LogWriter<'_> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let mut guard = self.0.file.lock().unwrap_or_else(|e| e.into_inner());
        guard.write(buf)
    }

    fn flush(&mut self) -> io::Result<()> {
        let mut guard = self.0.file.lock().unwrap_or_else(|e| e.into_inner());
        guard.flush()
    }
}

/// Initializes brief file logging + panic hook once per process.
/// Safe to call in both `--daemon` and `--ui` phases.
pub fn init_logging(phase: &'static str) -> Option<PathBuf> {
    LOG_INIT
        .get_or_init(|| {
            let path = default_log_path()?;
            if let Some(parent) = path.parent() {
                let _ = fs::create_dir_all(parent);
            }
            if let Ok(meta) = fs::metadata(&path) {
                if meta.len() > MAX_LOG_BYTES {
                    let prev = path.with_extension("log.prev");
                    let _ = fs::rename(&path, prev);
                }
            }

            let file = OpenOptions::new()
                .create(true)
                .append(true)
                .open(&path)
                .ok()?;

            let writer = std::sync::Arc::new(SharedFileWriter {
                file: Mutex::new(file),
            });

            let subscriber = tracing_subscriber::fmt()
                .with_writer(LogMakeWriter(writer))
                .with_ansi(false)
                .with_target(false)
                .with_level(true)
                .compact()
                .finish();

            let _ = tracing::subscriber::set_global_default(subscriber);

            let prev_hook = std::panic::take_hook();
            std::panic::set_hook(Box::new(move |info| {
                let loc = info
                    .location()
                    .map(|l| format!("{}:{}", l.file(), l.line()))
                    .unwrap_or_else(|| "unknown".to_string());
                tracing::error!(phase, location = %loc, panic = %info, "unhandled panic");
                prev_hook(info);
            }));

            tracing::info!(phase, version = env!("CARGO_PKG_VERSION"), "vellum started");
            Some(path)
        })
        .clone()
}
