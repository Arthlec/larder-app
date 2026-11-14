use chrono::NaiveDate;
use larder_application::ports::Clock;

/// The device's local date.
pub struct SystemClock;

impl Clock for SystemClock {
    fn today(&self) -> NaiveDate {
        chrono::Local::now().date_naive()
    }
}
