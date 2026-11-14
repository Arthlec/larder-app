use larder_application::PlannedReminder;
use larder_application::error::AppResult;
use larder_application::ports::ReminderScheduler;

/// For platforms without background delivery (desktop, iOS for now): the
/// plan is dropped, and the app shows the day's reminder when it starts.
pub struct NoopScheduler;

impl ReminderScheduler for NoopScheduler {
    fn schedule(&self, _plan: &[PlannedReminder]) -> AppResult<()> {
        Ok(())
    }
}

/// The plan as the Android side reads it:
/// `[{"on":"2026-11-14","title":"...","body":"..."}]`.
/// `ReminderWorker.kt` in `crates/app/android` parses this format.
pub fn plan_json(plan: &[PlannedReminder]) -> String {
    serde_json::to_string(plan).expect("a list of strings and dates always serialises")
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::NaiveDate;

    #[test]
    fn json_format_read_by_the_android_worker() {
        let plan = [PlannedReminder {
            on: NaiveDate::from_ymd_opt(2026, 11, 4).unwrap(),
            title: "Food to use soon".into(),
            body: "Milk expires \"today\"".into(),
        }];
        assert_eq!(
            plan_json(&plan),
            r#"[{"on":"2026-11-04","title":"Food to use soon","body":"Milk expires \"today\""}]"#
        );
        assert_eq!(plan_json(&[]), "[]");
    }

    #[test]
    fn noop_accepts_any_plan() {
        assert!(NoopScheduler.schedule(&[]).is_ok());
    }
}
