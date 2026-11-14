use std::sync::Arc;

use chrono::{Days, NaiveDate};
use larder_domain::ExpiryStatus;
use serde::Serialize;

use crate::error::AppResult;
use crate::pantry::PantryService;
use crate::ports::{Clock, Notifier, ReminderScheduler, SettingsRepository};

/// Title of every expiry reminder.
pub const REMINDER_TITLE: &str = "Food to use soon";

/// How many days ahead reminders are planned for platforms that deliver them
/// in the background (Android).
pub const PLAN_DAYS: u32 = 14;

/// The reminder to show on one day, computed in advance from the pantry.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct PlannedReminder {
    /// Day it is for, serialised as `YYYY-MM-DD`.
    pub on: NaiveDate,
    pub title: String,
    pub body: String,
}

/// Expiry reminders: at most one notification a day, summarising what is
/// expired or about to be.
#[derive(Clone)]
pub struct ReminderService {
    pantry: PantryService,
    settings: Arc<dyn SettingsRepository>,
    clock: Arc<dyn Clock>,
    notifier: Arc<dyn Notifier>,
    scheduler: Arc<dyn ReminderScheduler>,
}

impl ReminderService {
    pub fn new(
        pantry: PantryService,
        settings: Arc<dyn SettingsRepository>,
        clock: Arc<dyn Clock>,
        notifier: Arc<dyn Notifier>,
        scheduler: Arc<dyn ReminderScheduler>,
    ) -> Self {
        Self {
            pantry,
            settings,
            clock,
            notifier,
            scheduler,
        }
    }

    /// The reminders for today and the following `days - 1` days, as the
    /// pantry stands now. Days with nothing to report are left out.
    pub fn plan(&self, days: u32) -> AppResult<Vec<PlannedReminder>> {
        let lead_days = self.settings.load()?.reminder_lead_days;
        let items = self.pantry.list()?;
        let today = self.clock.today();
        Ok((0..days)
            .filter_map(|offset| today.checked_add_days(Days::new(offset.into())))
            .filter_map(|day| {
                let due: Vec<(&str, ExpiryStatus)> = items
                    .iter()
                    .map(|item| (item.name.as_str(), item.expiry_status(day, lead_days)))
                    .filter(|(_, status)| status.needs_attention())
                    .collect();
                summary(&due).map(|body| PlannedReminder {
                    on: day,
                    title: REMINDER_TITLE.into(),
                    body,
                })
            })
            .collect())
    }

    /// Hands the next [`PLAN_DAYS`] of reminders to the platform scheduler.
    /// Call it whenever the pantry may have changed (start-up, edits, sync).
    pub fn reschedule(&self) -> AppResult<usize> {
        let plan = self.plan(PLAN_DAYS)?;
        self.scheduler.schedule(&plan)?;
        Ok(plan.len())
    }

    /// Sends today's reminder if one is due. Returns whether it was sent.
    pub fn check_and_notify(&self) -> AppResult<bool> {
        let mut settings = self.settings.load()?;
        let today = self.clock.today();
        if settings.last_reminder_on == Some(today) {
            return Ok(false);
        }
        let items = self.pantry.needing_attention(settings.reminder_lead_days)?;
        let Some(body) = summary(
            &items
                .iter()
                .map(|(i, s)| (i.name.as_str(), *s))
                .collect::<Vec<_>>(),
        ) else {
            return Ok(false);
        };
        self.notifier.notify(REMINDER_TITLE, &body)?;
        // Recorded only after a successful notification, so a failure is
        // retried on the next check.
        settings.last_reminder_on = Some(today);
        self.settings.save(&settings)?;
        Ok(true)
    }
}

/// "Milk expires today, Ham expired 2 days ago and 3 more".
fn summary(items: &[(&str, ExpiryStatus)]) -> Option<String> {
    if items.is_empty() {
        return None;
    }
    const SHOWN: usize = 3;
    let mut parts: Vec<String> = items
        .iter()
        .take(SHOWN)
        .map(|(name, status)| {
            let label = status.label();
            let mut chars = label.chars();
            let lowered = match chars.next() {
                Some(first) => first.to_lowercase().collect::<String>() + chars.as_str(),
                None => String::new(),
            };
            format!("{name} {lowered}")
        })
        .collect();
    if items.len() > SHOWN {
        parts.push(format!("and {} more", items.len() - SHOWN));
    }
    Some(parts.join(", "))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pantry::NewPantryItem;
    use crate::testing::{
        FixedClock, MemRepo, MemSettings, RecordingNotifier, RecordingScheduler, day,
    };
    use larder_domain::{FoodCategory, IngredientCatalogue, PantryItem, StorageLocation, Unit};

    struct Fixture {
        reminders: ReminderService,
        pantry: PantryService,
        notifier: Arc<RecordingNotifier>,
        scheduler: Arc<RecordingScheduler>,
    }

    fn fixture(notifier: RecordingNotifier) -> Fixture {
        let clock = Arc::new(FixedClock(day(14)));
        let pantry = PantryService::new(
            Arc::new(MemRepo::<PantryItem>::default()),
            clock.clone(),
            Arc::new(IngredientCatalogue::bundled()),
        );
        let notifier = Arc::new(notifier);
        let scheduler = Arc::new(RecordingScheduler::default());
        Fixture {
            reminders: ReminderService::new(
                pantry.clone(),
                Arc::new(MemSettings::default()),
                clock,
                notifier.clone(),
                scheduler.clone(),
            ),
            pantry,
            notifier,
            scheduler,
        }
    }

    fn add(pantry: &PantryService, name: &str, expires: u32) {
        pantry
            .add(NewPantryItem {
                name: name.into(),
                category: FoodCategory::Other,
                location: StorageLocation::Fridge,
                quantity: 1.0,
                unit: Unit::Piece,
                expires_on: Some(day(expires)),
            })
            .unwrap();
    }

    #[test]
    fn nothing_expiring_sends_nothing() {
        let f = fixture(RecordingNotifier::default());
        add(&f.pantry, "jam", 30);
        assert!(!f.reminders.check_and_notify().unwrap());
        assert!(f.notifier.sent().is_empty());
    }

    #[test]
    fn expiring_items_trigger_one_notification() {
        let f = fixture(RecordingNotifier::default());
        add(&f.pantry, "Milk", 14);
        add(&f.pantry, "Ham", 12);
        assert!(f.reminders.check_and_notify().unwrap());
        let sent = f.notifier.sent();
        assert_eq!(sent.len(), 1);
        assert_eq!(sent[0].0, "Food to use soon");
        assert_eq!(sent[0].1, "Ham expired 2 days ago, Milk expires today");
    }

    #[test]
    fn only_one_reminder_per_day() {
        let f = fixture(RecordingNotifier::default());
        add(&f.pantry, "Milk", 14);
        assert!(f.reminders.check_and_notify().unwrap());
        assert!(!f.reminders.check_and_notify().unwrap());
        assert_eq!(f.notifier.sent().len(), 1);
    }

    #[test]
    fn failed_notification_is_retried() {
        let f = fixture(RecordingNotifier::failing());
        add(&f.pantry, "Milk", 14);
        assert!(f.reminders.check_and_notify().is_err());
        f.notifier.set_failing(false);
        assert!(f.reminders.check_and_notify().unwrap());
    }

    #[test]
    fn long_lists_are_truncated() {
        let items: Vec<(&str, ExpiryStatus)> = ["a", "b", "c", "d", "e"]
            .into_iter()
            .map(|n| (n, ExpiryStatus::ExpiringSoon { days_left: 1 }))
            .collect();
        assert_eq!(
            summary(&items).unwrap(),
            "a expires tomorrow, b expires tomorrow, c expires tomorrow, and 2 more"
        );
        assert_eq!(summary(&[]), None);
    }

    // Today is day 14; the default lead time is 3 days.

    #[test]
    fn empty_pantry_plans_nothing() {
        let f = fixture(RecordingNotifier::default());
        assert!(f.reminders.plan(PLAN_DAYS).unwrap().is_empty());
    }

    #[test]
    fn plan_starts_when_the_item_enters_the_lead_time() {
        let f = fixture(RecordingNotifier::default());
        add(&f.pantry, "Yogurt", 20);
        let plan = f.reminders.plan(PLAN_DAYS).unwrap();
        // Day 20 minus 3 days of lead time: from day 17 on.
        assert_eq!(plan.first().unwrap().on, day(17));
        assert_eq!(plan.first().unwrap().body, "Yogurt expires in 3 days");
        assert_eq!(plan.first().unwrap().title, REMINDER_TITLE);
        let on_day = |d| plan.iter().find(|r| r.on == day(d)).unwrap().body.clone();
        assert_eq!(on_day(20), "Yogurt expires today");
        assert_eq!(on_day(21), "Yogurt expired yesterday");
        // Expired food keeps being reported until it is removed.
        assert_eq!(plan.last().unwrap().on, day(27));
        assert_eq!(plan.len(), 11);
    }

    #[test]
    fn plan_covers_the_requested_days_only() {
        let f = fixture(RecordingNotifier::default());
        add(&f.pantry, "Milk", 14);
        let plan = f.reminders.plan(2).unwrap();
        assert_eq!(
            plan.iter().map(|r| r.on).collect::<Vec<_>>(),
            vec![day(14), day(15)]
        );
    }

    #[test]
    fn plan_lists_every_item_due_that_day() {
        let f = fixture(RecordingNotifier::default());
        for name in ["a", "b", "c", "d"] {
            add(&f.pantry, name, 15);
        }
        add(&f.pantry, "later", 25);
        let plan = f.reminders.plan(1).unwrap();
        assert_eq!(
            plan[0].body,
            "a expires tomorrow, b expires tomorrow, c expires tomorrow, and 1 more"
        );
    }

    #[test]
    fn reschedule_hands_the_plan_to_the_scheduler() {
        let f = fixture(RecordingNotifier::default());
        assert_eq!(f.reminders.reschedule().unwrap(), 0);
        assert_eq!(f.scheduler.last(), Some(vec![]));
        add(&f.pantry, "Milk", 14);
        assert_eq!(f.reminders.reschedule().unwrap(), PLAN_DAYS as usize);
        assert_eq!(f.scheduler.last().unwrap().len(), PLAN_DAYS as usize);
        // Planning does not count as showing today's reminder.
        assert!(f.reminders.check_and_notify().unwrap());
    }
}
