//! Startup/unhandled crash report formatting matching `StartupDiagnostics.cs`.
//! Distinct startup failures bypass logger rate limiting so root causes are never hidden.

use std::path::Path;

pub fn format_startup_failure_report(
    app_version: &str,
    error_kind: &str,
    message: &str,
    os_description: &str,
    log_path: &Path,
) -> (String, String) {
    let log_entry = format!(
        "{error_kind}: {message}\nPreySense {app_version} startup/application failure\n{os_description}"
    );
    let user_dialog = format!(
        "PreySense could not start.\n\n{message}\n\nError log: {}",
        log_path.display()
    );
    (log_entry, user_dialog)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_log_entry_and_dialog_message_with_log_path() {
        let (log, dialog) = format_startup_failure_report(
            "3.4.8.5",
            "ConfigError",
            "Unsupported schema version 9",
            "Windows 11",
            Path::new(r"D:\Applications\PreySense\preysense.log"),
        );
        assert!(log.contains("ConfigError: Unsupported schema version 9"));
        assert!(log.contains("PreySense 3.4.8.5"));
        assert!(dialog.contains("preysense.log"));
    }
}
