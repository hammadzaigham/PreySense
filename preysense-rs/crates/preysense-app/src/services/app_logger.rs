//! Application logging session wrapping `preysense_config::logger::BoundedFileLogger`
//! (`preysense.log` beside `PreySense.exe`, 20 MB cap trimmed to ~10 MB, zero rotations)
//! with panic-hook crash formatting that preserves `panic = "unwind"`.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use preysense_config::logger::{BoundedFileLogger, LogLevel, LoggerConfig};

use crate::crash_report::format_startup_failure_report;

/// Owns the bounded async logger for the process lifetime.
#[derive(Clone, Debug)]
pub struct AppLogSession {
    logger: Arc<BoundedFileLogger>,
}

impl AppLogSession {
    /// Creates a lazy logger beside `PreySense.exe` (`%LOCALAPPDATA%\PreySense` fallback).
    /// Does NOT spawn the writer thread until the first accepted log line.
    pub fn beside_exe(debug_enabled: bool) -> Self {
        Self::with_config(LoggerConfig::default_beside_exe(), debug_enabled)
    }

    /// Creates a lazy logger targeting an explicit directory (e.g., tests or portable mode).
    pub fn in_dir(dir: impl Into<PathBuf>, debug_enabled: bool) -> Self {
        Self::with_config(LoggerConfig::new(dir), debug_enabled)
    }

    fn with_config(config: LoggerConfig, debug_enabled: bool) -> Self {
        let logger = BoundedFileLogger::new(config);
        logger.set_minimum_level(if debug_enabled {
            LogLevel::Debug
        } else {
            LogLevel::Information
        });
        Self {
            logger: Arc::new(logger),
        }
    }

    pub fn logger(&self) -> &BoundedFileLogger {
        &self.logger
    }

    pub fn logger_arc(&self) -> Arc<BoundedFileLogger> {
        Arc::clone(&self.logger)
    }

    pub fn active_log_path(&self) -> PathBuf {
        self.logger.active_log_path()
    }

    pub fn set_debug_enabled(&self, enabled: bool) {
        self.logger.set_minimum_level(if enabled {
            LogLevel::Debug
        } else {
            LogLevel::Information
        });
    }

    pub fn record_crash(&self, source: &str, detail: &str) {
        let log_path = self.active_log_path();
        let (entry, _) = format_startup_failure_report(
            preysense_defs::APP_VERSION,
            source,
            detail,
            std::env::consts::OS,
            &log_path,
        );
        self.logger.critical(&entry);
        let _ = self.logger.flush(Duration::from_secs(2));
    }

    /// Installs a process panic hook that logs sanitized panic info before delegating
    /// to the previous hook so unwinding and `catch_unwind` boundaries stay intact.
    pub fn install_panic_hook(&self) {
        let weak = Arc::downgrade(&self.logger);
        let previous = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            if let Some(logger) = weak.upgrade() {
                let location = info
                    .location()
                    .map(|l| format!("{}:{}", l.file(), l.line()))
                    .unwrap_or_else(|| "unknown".to_owned());
                let payload = info
                    .payload()
                    .downcast_ref::<&str>()
                    .copied()
                    .or_else(|| info.payload().downcast_ref::<String>().map(String::as_str))
                    .unwrap_or("non-string panic payload");
                let log_path = logger.active_log_path();
                let (entry, _) = format_startup_failure_report(
                    preysense_defs::APP_VERSION,
                    "rust-panic",
                    &format!("{location}: {payload}"),
                    std::env::consts::OS,
                    &log_path,
                );
                logger.try_critical(&entry);
                let _ = logger.try_flush(Duration::from_secs(1));
            }
            previous(info);
        }));
    }

    /// Flushes queued records and cleanly stops the background writer thread.
    pub fn shutdown(&self) {
        self.logger.shutdown();
    }

    pub fn log_path_exists(&self) -> bool {
        let p: PathBuf = self.active_log_path();
        Path::new(&p).exists()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::time::{SystemTime, UNIX_EPOCH};

    #[test]
    fn remains_lazy_until_first_message_and_flushes_cleanly() {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        let dir = std::env::temp_dir().join(format!("preysense_app_log_{nanos}"));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("temp dir");

        let session = AppLogSession::in_dir(&dir, false);
        assert!(!session.logger().is_worker_started());
        assert!(!session.logger().is_debug_enabled());

        session.logger().info("PreySense startup test");
        assert!(session.logger().is_worker_started());
        session.shutdown();

        let text = fs::read_to_string(session.active_log_path()).expect("read log");
        assert!(text.contains("PreySense startup test"));
        let _ = fs::remove_dir_all(&dir);
    }
}
