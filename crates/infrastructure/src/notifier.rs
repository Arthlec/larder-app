#[cfg(not(target_os = "android"))]
use larder_application::{error::AppResult, ports::Notifier};

/// Shows a notification through the operating system.
///
/// Desktop (Linux, macOS, Windows): implemented with `notify-rust`.
/// iOS: not implemented yet. The call fails, so the reminder use case does
/// not record the reminder as shown; the app surfaces expiring food in its
/// own UI instead. See the README roadmap.
/// Android: not used; the app crate has its own notifier, which calls the
/// Kotlin plugin in `crates/app/android`.
pub struct SystemNotifier;

#[cfg(not(any(target_os = "android", target_os = "ios")))]
impl Notifier for SystemNotifier {
    fn notify(&self, title: &str, body: &str) -> AppResult<()> {
        notify_rust::Notification::new()
            .appname("Larder")
            .summary(title)
            .body(body)
            .show()
            .map(|_| ())
            .map_err(|e| larder_application::AppError::Storage(format!("notification failed: {e}")))
    }
}

#[cfg(target_os = "ios")]
impl Notifier for SystemNotifier {
    fn notify(&self, _title: &str, _body: &str) -> AppResult<()> {
        Err(larder_application::AppError::Storage(
            "system notifications are not implemented on this platform yet".into(),
        ))
    }
}
