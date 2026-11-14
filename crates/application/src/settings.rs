use std::sync::Arc;

use chrono::NaiveDate;
use larder_domain::{DietProfile, MatchSettings};
use serde::{Deserialize, Serialize};

use crate::error::AppResult;
use crate::ports::SettingsRepository;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum RecipeProvider {
    /// Free, no key needed.
    #[default]
    TheMealDb,
    /// Needs the user's own API key.
    Spoonacular,
}

/// A signed-in connection to the household server.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Session {
    pub server_url: String,
    /// SHA-256 of the server's certificate, lowercase hex, confirmed by the
    /// user. `None` when a public certificate authority vouches for it.
    pub server_fingerprint: Option<String>,
    pub username: String,
    pub token: String,
    #[serde(default)]
    pub household: Option<String>,
    #[serde(default)]
    pub invite_code: Option<String>,
}

/// Per-device preferences. Not synced: the diet is personal.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// `None` until the user has answered the onboarding question.
    pub profile: Option<DietProfile>,
    pub reminder_lead_days: u32,
    pub max_missing: usize,
    pub staples: Vec<String>,
    pub provider: RecipeProvider,
    pub spoonacular_key: Option<String>,
    pub session: Option<Session>,
    /// Day the last expiry reminder was shown, to show at most one a day.
    pub last_reminder_on: Option<NaiveDate>,
}

impl Default for Settings {
    fn default() -> Self {
        let m = MatchSettings::default();
        Self {
            profile: None,
            reminder_lead_days: m.lead_days,
            max_missing: m.max_missing,
            staples: m.staples,
            provider: RecipeProvider::default(),
            spoonacular_key: None,
            session: None,
            last_reminder_on: None,
        }
    }
}

impl Settings {
    pub fn match_settings(&self) -> MatchSettings {
        MatchSettings {
            max_missing: self.max_missing,
            lead_days: self.reminder_lead_days,
            staples: self.staples.clone(),
        }
    }
}

#[derive(Clone)]
pub struct SettingsService {
    repo: Arc<dyn SettingsRepository>,
}

impl SettingsService {
    pub fn new(repo: Arc<dyn SettingsRepository>) -> Self {
        Self { repo }
    }

    pub fn get(&self) -> AppResult<Settings> {
        self.repo.load()
    }

    /// The app must ask for the diet before anything else.
    pub fn needs_onboarding(&self) -> AppResult<bool> {
        Ok(self.repo.load()?.profile.is_none())
    }

    pub fn set_profile(&self, profile: DietProfile) -> AppResult<()> {
        self.update(|s| s.profile = Some(profile))
    }

    pub fn update(&self, change: impl FnOnce(&mut Settings)) -> AppResult<()> {
        let mut settings = self.repo.load()?;
        change(&mut settings);
        self.repo.save(&settings)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::MemSettings;
    use larder_domain::{Diet, Exclusion};

    #[test]
    fn fresh_install_needs_onboarding() {
        let service = SettingsService::new(Arc::new(MemSettings::default()));
        assert!(service.needs_onboarding().unwrap());
    }

    #[test]
    fn setting_profile_completes_onboarding() {
        let service = SettingsService::new(Arc::new(MemSettings::default()));
        let profile = DietProfile::with_exclusions(Diet::Vegetarian, [Exclusion::Gluten]);
        service.set_profile(profile.clone()).unwrap();
        assert!(!service.needs_onboarding().unwrap());
        assert_eq!(service.get().unwrap().profile, Some(profile));
    }

    #[test]
    fn update_changes_only_what_is_asked() {
        let service = SettingsService::new(Arc::new(MemSettings::default()));
        service.update(|s| s.reminder_lead_days = 7).unwrap();
        let s = service.get().unwrap();
        assert_eq!(s.reminder_lead_days, 7);
        assert_eq!(s.max_missing, Settings::default().max_missing);
    }

    #[test]
    fn defaults_mirror_domain_match_settings() {
        assert_eq!(
            Settings::default().match_settings(),
            MatchSettings::default()
        );
    }
}
