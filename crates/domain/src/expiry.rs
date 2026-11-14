use chrono::NaiveDate;
use serde::{Deserialize, Serialize};

/// How close an item is to its expiry date.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ExpiryStatus {
    /// No expiry date recorded.
    Unknown,
    Fresh,
    /// Expires within the reminder lead time; `days_left` is 0 on the last day.
    ExpiringSoon {
        days_left: u32,
    },
    Expired {
        days_ago: u32,
    },
}

impl ExpiryStatus {
    pub fn of(expires_on: Option<NaiveDate>, today: NaiveDate, lead_days: u32) -> Self {
        let Some(date) = expires_on else {
            return Self::Unknown;
        };
        let days = (date - today).num_days();
        if days < 0 {
            Self::Expired {
                days_ago: days.unsigned_abs() as u32,
            }
        } else if days <= i64::from(lead_days) {
            Self::ExpiringSoon {
                days_left: days as u32,
            }
        } else {
            Self::Fresh
        }
    }

    pub fn needs_attention(self) -> bool {
        matches!(self, Self::ExpiringSoon { .. } | Self::Expired { .. })
    }

    pub fn is_expired(self) -> bool {
        matches!(self, Self::Expired { .. })
    }

    pub fn label(self) -> String {
        match self {
            Self::Unknown => String::new(),
            Self::Fresh => "Fresh".to_string(),
            Self::ExpiringSoon { days_left: 0 } => "Expires today".to_string(),
            Self::ExpiringSoon { days_left: 1 } => "Expires tomorrow".to_string(),
            Self::ExpiringSoon { days_left } => format!("Expires in {days_left} days"),
            Self::Expired { days_ago: 1 } => "Expired yesterday".to_string(),
            Self::Expired { days_ago } => format!("Expired {days_ago} days ago"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn d(day: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(2026, 11, day).unwrap()
    }

    #[test]
    fn no_date_is_unknown() {
        assert_eq!(ExpiryStatus::of(None, d(10), 3), ExpiryStatus::Unknown);
    }

    #[test]
    fn beyond_lead_time_is_fresh() {
        assert_eq!(ExpiryStatus::of(Some(d(14)), d(10), 3), ExpiryStatus::Fresh);
    }

    #[test]
    fn lead_time_boundary_is_inclusive() {
        assert_eq!(
            ExpiryStatus::of(Some(d(13)), d(10), 3),
            ExpiryStatus::ExpiringSoon { days_left: 3 }
        );
    }

    #[test]
    fn expiry_day_itself_is_still_usable() {
        let status = ExpiryStatus::of(Some(d(10)), d(10), 3);
        assert_eq!(status, ExpiryStatus::ExpiringSoon { days_left: 0 });
        assert!(!status.is_expired());
        assert_eq!(status.label(), "Expires today");
    }

    #[test]
    fn day_after_is_expired() {
        let status = ExpiryStatus::of(Some(d(9)), d(10), 3);
        assert_eq!(status, ExpiryStatus::Expired { days_ago: 1 });
        assert!(status.needs_attention());
    }

    #[test]
    fn zero_lead_time_only_flags_today() {
        assert_eq!(ExpiryStatus::of(Some(d(11)), d(10), 0), ExpiryStatus::Fresh);
        assert!(ExpiryStatus::of(Some(d(10)), d(10), 0).needs_attention());
    }
}
