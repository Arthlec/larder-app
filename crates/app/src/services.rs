use std::path::PathBuf;
use std::sync::{Arc, OnceLock};

use larder_application::error::AppResult;
use larder_application::ports::{Notifier, ReminderScheduler};
use larder_application::{
    PantryService, RecipeService, ReminderService, SettingsService, ShoppingService, SyncService,
};
use larder_domain::IngredientCatalogue;
use larder_infrastructure::db_key::DatabaseKeyStore;
use larder_infrastructure::{Database, HttpServerGateway, Opened, ProviderSelector, SystemClock};

/// Every use case, wired to its adapters.
pub struct Services {
    pub settings: SettingsService,
    pub pantry: PantryService,
    pub shopping: ShoppingService,
    pub recipes: RecipeService,
    pub reminders: ReminderService,
    pub sync: SyncService,
    /// Something to tell the user once the UI is up.
    pub startup_notice: Option<String>,
}

impl Services {
    pub fn build() -> AppResult<Self> {
        let database = data_dir().join("larder.db");
        let key = key_store(&database).load_or_create()?;
        let (db, opened) = Database::open_or_set_aside(&database, &key)?;
        let startup_notice = match opened {
            Opened::Normally => None,
            Opened::SetAside(_) => Some(
                "The saved data could not be read on this device and was set aside. \
                 Sign in to your household server again to get the shared data back."
                    .to_string(),
            ),
        };
        let clock = Arc::new(SystemClock);
        let catalogue = Arc::new(IngredientCatalogue::bundled());
        let pantry_repo = Arc::new(db.pantry());
        let settings_repo = Arc::new(db.settings());

        let pantry = PantryService::new(pantry_repo.clone(), clock.clone(), catalogue.clone());
        Ok(Self {
            settings: SettingsService::new(settings_repo.clone()),
            shopping: ShoppingService::new(
                Arc::new(db.shopping()),
                pantry_repo.clone(),
                clock.clone(),
                catalogue.clone(),
            ),
            recipes: RecipeService::new(
                Arc::new(db.recipes()),
                pantry_repo,
                settings_repo.clone(),
                clock.clone(),
                catalogue.clone(),
                Arc::new(ProviderSelector::new(db.clone(), catalogue.clone())?),
            ),
            reminders: ReminderService::new(
                pantry.clone(),
                settings_repo.clone(),
                clock,
                notifier(),
                scheduler(),
            ),
            sync: SyncService::new(
                Arc::new(db.sync_store()),
                Arc::new(HttpServerGateway::new()),
                settings_repo,
            ),
            pantry,
            startup_notice,
        })
    }
}

/// Where the database key is kept: the Android Keystore, or the OS keychain.
fn key_store(database: &std::path::Path) -> Box<dyn DatabaseKeyStore> {
    #[cfg(target_os = "android")]
    {
        let _ = database;
        Box::new(crate::android::AndroidKeyStore)
    }
    #[cfg(not(target_os = "android"))]
    {
        larder_infrastructure::db_key::default_key_store(database)
    }
}

/// System notifications: the Kotlin plugin on Android, `notify-rust` elsewhere.
fn notifier() -> Arc<dyn Notifier> {
    #[cfg(target_os = "android")]
    {
        Arc::new(crate::android::AndroidNotifier)
    }
    #[cfg(not(target_os = "android"))]
    {
        Arc::new(larder_infrastructure::SystemNotifier)
    }
}

/// Background delivery of planned reminders exists on Android only.
fn scheduler() -> Arc<dyn ReminderScheduler> {
    #[cfg(target_os = "android")]
    {
        Arc::new(crate::android::AndroidScheduler)
    }
    #[cfg(not(target_os = "android"))]
    {
        Arc::new(larder_infrastructure::NoopScheduler)
    }
}

/// Where the database lives.
fn data_dir() -> PathBuf {
    if let Ok(dir) = std::env::var("LARDER_DATA_DIR") {
        return PathBuf::from(dir);
    }
    #[cfg(target_os = "android")]
    {
        // The app's private files directory. The fixed path is where it is
        // for the phone's main user; it matches `identifier` in Dioxus.toml.
        crate::android::files_dir()
            .unwrap_or_else(|| PathBuf::from("/data/data/com.larder.app/files"))
    }
    #[cfg(not(target_os = "android"))]
    {
        let base = std::env::var("XDG_DATA_HOME")
            .map(PathBuf::from)
            .or_else(|_| std::env::var("HOME").map(|h| PathBuf::from(h).join(".local/share")))
            .or_else(|_| std::env::var("APPDATA").map(PathBuf::from))
            .unwrap_or_else(|_| PathBuf::from("."));
        base.join("larder")
    }
}

static SERVICES: OnceLock<Services> = OnceLock::new();

pub fn install(services: Services) {
    // Called once from main, before the UI starts.
    let _ = SERVICES.set(services);
}

/// The use cases, from anywhere in the UI.
pub fn svc() -> &'static Services {
    SERVICES
        .get()
        .expect("services are installed before the UI starts")
}
