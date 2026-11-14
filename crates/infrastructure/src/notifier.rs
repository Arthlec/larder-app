use larder_application::error::AppResult;
use larder_application::ports::Notifier;

/// Shows a notification through the operating system.
///
/// Desktop (Linux, macOS, Windows): implemented with `notify-rust`.
/// Android and iOS: not implemented yet. The call fails, so the reminder
/// use case does not record the reminder as shown; the app surfaces expiring
/// food in its own UI instead. See the README roadmap.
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

#[cfg(any(target_os = "android", target_os = "ios"))]
impl Notifier for SystemNotifier {
    fn notify(&self, _title: &str, _body: &str) -> AppResult<()> {
        Err(larder_application::AppError::Storage(
            "system notifications are not implemented on this platform yet".into(),
        ))
    }
}
