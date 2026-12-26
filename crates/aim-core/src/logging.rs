//! Structured logging with credential redaction.
//!
//! Logs go to a rolling file in the application data directory (and to stdout
//! when running the CLI). Every line passes through [`RedactionWriter`], which
//! masks anything that looks like an API key or bearer token, so credentials
//! can never reach a log file even if a provider error message echoes them.

use crate::security::redact;
use std::fs::{File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

/// File writer that redacts credentials before writing.
#[derive(Clone)]
pub struct RedactionWriter {
    inner: Arc<Mutex<File>>,
    path: PathBuf,
}

impl RedactionWriter {
    pub fn new(path: &Path) -> io::Result<Self> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        // Keep the log file bounded: rotate at ~5 MB.
        if let Ok(meta) = std::fs::metadata(path) {
            if meta.len() > 5 * 1024 * 1024 {
                let _ = std::fs::rename(path, path.with_extension("log.1"));
            }
        }
        let file = OpenOptions::new().create(true).append(true).open(path)?;
        Ok(RedactionWriter { inner: Arc::new(Mutex::new(file)), path: path.to_path_buf() })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn write_line(&self, line: &str) {
        let clean = redact(line);
        if let Ok(mut f) = self.inner.lock() {
            let _ = writeln!(f, "{clean}");
            let _ = f.flush();
        }
    }
}

impl Write for RedactionWriter {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let text = String::from_utf8_lossy(buf);
        let clean = redact(&text);
        if let Ok(mut f) = self.inner.lock() {
            f.write_all(clean.as_bytes())?;
        }
        Ok(buf.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        if let Ok(mut f) = self.inner.lock() {
            f.flush()?;
        }
        Ok(())
    }
}

/// Initialises `tracing` for the application. Returns the log file path when
/// file logging is active.
pub fn init_logging(app_data_dir: &Path, level: &str, also_stdout: bool) -> Option<PathBuf> {
    let filter = tracing_subscriber::EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new(level));

    let log_path = app_data_dir.join("logs").join("ai-usage-monitor.log");
    let writer = RedactionWriter::new(&log_path).ok();
    let path_out = writer.as_ref().map(|w| w.path().to_path_buf());

    let subscriber = tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_target(true)
        .with_ansi(false)
        .with_writer(move || -> Box<dyn Write> {
            match &writer {
                Some(w) => Box::new(w.clone()),
                None => Box::new(io::sink()),
            }
        });
    if also_stdout {
        let _ = tracing_subscriber::fmt()
            .with_env_filter(tracing_subscriber::EnvFilter::new(level))
            .with_ansi(false)
            .try_init();
    } else {
        let _ = subscriber.try_init();
    }
    path_out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn redacts_secrets_before_writing() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("test.log");
        let w = RedactionWriter::new(&path).unwrap();
        w.write_line("Authorization: Bearer sk-supersecrettoken failed");
        w.write_line("normal line");
        let content = std::fs::read_to_string(&path).unwrap();
        assert!(!content.contains("sk-supersecrettoken"));
        assert!(content.contains("normal line"));
    }

    #[test]
    fn creates_nested_log_directory() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("logs").join("deep").join("a.log");
        let w = RedactionWriter::new(&path).unwrap();
        w.write_line("hello");
        assert!(path.exists());
    }
}
