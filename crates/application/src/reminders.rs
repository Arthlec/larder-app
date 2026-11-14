use std::sync::Arc;

use larder_domain::ExpiryStatus;

use crate::error::AppResult;
use crate::pantry::PantryService;
use crate::ports::{Clock, Notifier, SettingsRepository};

/// Expiry reminders: at most one notification a day, summarising what is
/// expired or about to be.
#[derive(Clone)]
pub struct ReminderService {
    pantry: PantryService,
    settings: Arc<dyn SettingsRepository>,
    clock: Arc<dyn Clock>,
    notifier: Arc<dyn Notifier>,
}

impl ReminderService {
    pub fn new(
        pantry: PantryService,
        settings: Arc<dyn SettingsRepository>,
        clock: Arc<dyn Clock>,
        notifier: Arc<dyn Notifier>,
    ) -> Self {
        Self {
            pantry,
            settings,
            clock,
            notifier,
        }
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
        self.notifier.notify("Food to use soon", &body)?;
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
    use crate::testing::{FixedClock, MemRepo, MemSettings, RecordingNotifier, day};
    use larder_domain::{FoodCategory, IngredientCatalogue, PantryItem, StorageLocation, Unit};

    struct Fixture {
        reminders: ReminderService,
        pantry: PantryService,
        notifier: Arc<RecordingNotifier>,
    }

    fn fixture(notifier: RecordingNotifier) -> Fixture {
        let clock = Arc::new(FixedClock(day(14)));
        let pantry = PantryService::new(
            Arc::new(MemRepo::<PantryItem>::default()),
            clock.clone(),
            Arc::new(IngredientCatalogue::bundled()),
        );
        let notifier = Arc::new(notifier);
        Fixture {
            reminders: ReminderService::new(
                pantry.clone(),
                Arc::new(MemSettings::default()),
                clock,
                notifier.clone(),
            ),
            pantry,
            notifier,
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
}
