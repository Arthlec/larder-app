//! Two devices syncing through a real, running Larder server.
//!
//! Start the server from the `larder-server` repo, then:
//!
//! ```sh
//! LARDER_TEST_SERVER=https://127.0.0.1:8080 cargo test -p larder-infrastructure \
//!     --test server_e2e -- --ignored
//! ```
//!
//! The test accepts the fingerprint the server shows, as a user would after
//! comparing it, and checks that a wrong one is refused.

use std::sync::Arc;

use larder_application::ports::{Probe, Repository};
use larder_application::{AppError, SyncService};
use larder_domain::{
    FoodCategory, PantryItem, Recipe, RecipeIngredient, RecipeSource, ShoppingItem,
    StorageLocation, Unit, id_for_external,
};
use larder_infrastructure::{Database, HttpServerGateway};

struct Device {
    db: Database,
    sync: SyncService,
}

fn device() -> Device {
    Device::over(Database::in_memory().unwrap())
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as i64
}

impl Device {
    fn with_clock_behind_by(ms: i64) -> Self {
        Self::over(
            Database::in_memory()
                .unwrap()
                .with_clock(move || now_ms() - ms),
        )
    }

    fn over(db: Database) -> Self {
        let sync = SyncService::new(
            Arc::new(db.sync_store()),
            Arc::new(HttpServerGateway::new()),
            Arc::new(db.settings()),
        );
        Device { db, sync }
    }
}

#[tokio::test]
#[ignore = "needs a running larder-server (LARDER_TEST_SERVER)"]
async fn two_devices_share_pantry_shopping_list_and_recipes() {
    let url = std::env::var("LARDER_TEST_SERVER").expect("set LARDER_TEST_SERVER");
    // Unique names so the test can be re-run against the same server.
    let run = larder_domain::new_id().simple().to_string();
    let (ana_name, bob_name) = (format!("ana-{}", &run[20..]), format!("bob-{}", &run[20..]));
    let today = chrono::NaiveDate::from_ymd_opt(2026, 11, 14).unwrap();

    // A wrong pin is refused before any password is sent.
    let (url, probe) = device().sync.probe(&url).await.unwrap();
    let Probe::Unverified { fingerprint } = probe else {
        panic!("the test server has a self-signed certificate");
    };
    let pin = Some(fingerprint.as_str());
    let wrong = "0".repeat(64);
    let err = device()
        .sync
        .sign_in(&url, Some(&wrong), "nobody", "whatever1", false)
        .await
        .unwrap_err();
    assert_eq!(err, AppError::CertificateChanged);
    // No pin, and no public authority vouches for it.
    let err = device()
        .sync
        .sign_in(&url, None, "nobody", "whatever1", false)
        .await
        .unwrap_err();
    assert_eq!(err, AppError::UntrustedCertificate);

    // Ana has data before she ever signs in.
    let ana = device();
    let milk = PantryItem::new(
        "Milk",
        FoodCategory::Dairy,
        StorageLocation::Fridge,
        1.0,
        Unit::Litre,
        Some(today),
        today,
    )
    .unwrap();
    ana.db.pantry().save(&milk).unwrap();
    let eggs = ShoppingItem::new("Eggs", FoodCategory::Egg, 6.0, Unit::Piece).unwrap();
    ana.db.shopping().save(&eggs).unwrap();
    let own = Recipe::own(
        "Omelette",
        vec![RecipeIngredient::new("eggs", "3")],
        "Whisk and fry.",
    )
    .unwrap();
    ana.db.recipes().save(&own).unwrap();
    let mut favourite = own.clone();
    favourite.id = id_for_external("themealdb:52772");
    favourite.title = "Teriyaki Chicken Casserole".into();
    favourite.source = RecipeSource::Favourite;
    favourite.external_id = Some("themealdb:52772".into());
    ana.db.recipes().save(&favourite).unwrap();

    ana.sync
        .sign_in(&url, pin, &ana_name, "correct horse", true)
        .await
        .unwrap();
    let session = ana.sync.create_household("Test home").await.unwrap();
    let code = session.invite_code.clone().unwrap();
    let report = ana.sync.sync().await.unwrap();
    assert_eq!(report.pushed, 4);

    // Bob joins with the invite code and receives everything.
    let bob = device();
    bob.sync
        .sign_in(&url, pin, &bob_name, "battery staple", true)
        .await
        .unwrap();
    let joined = bob.sync.join_household(&code).await.unwrap();
    assert_eq!(joined.household.as_deref(), Some("Test home"));
    let report = bob.sync.sync().await.unwrap();
    assert_eq!(report.pulled, 4);
    assert_eq!(bob.db.pantry().list().unwrap(), std::slice::from_ref(&milk));
    assert_eq!(
        bob.db.shopping().list().unwrap(),
        std::slice::from_ref(&eggs)
    );
    let mut recipes = bob.db.recipes().list().unwrap();
    recipes.sort_by_key(|r| r.title.clone());
    assert_eq!(recipes, [own.clone(), favourite.clone()]);
    assert_eq!(recipes[1].source, RecipeSource::Favourite);

    // Bob uses up the milk and ticks the eggs; Ana sees both changes.
    tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    bob.db.pantry().delete(milk.id).unwrap();
    let mut ticked = eggs.clone();
    ticked.checked = true;
    bob.db.shopping().save(&ticked).unwrap();
    assert_eq!(bob.sync.sync().await.unwrap().pushed, 2);
    let report = ana.sync.sync().await.unwrap();
    assert_eq!(report.pulled, 2);
    assert!(ana.db.pantry().list().unwrap().is_empty());
    assert_eq!(ana.db.shopping().list().unwrap(), [ticked]);

    // A third sync has nothing to do.
    let idle = ana.sync.sync().await.unwrap();
    assert_eq!((idle.pushed, idle.pulled), (0, 0));

    // Signing in again on a new device restores the household and its data.
    let phone = device();
    let session = phone
        .sync
        .sign_in(&url, pin, &ana_name, "correct horse", false)
        .await
        .unwrap();
    assert_eq!(session.household.as_deref(), Some("Test home"));
    phone.sync.sync().await.unwrap();
    assert_eq!(phone.db.recipes().list().unwrap().len(), 2);
    assert!(phone.db.pantry().list().unwrap().is_empty());

    // A device whose clock is an hour behind edits the eggs after Bob
    // changed them again. Its edit is dated before Bob's and loses; the
    // device must end with Bob's version, not keep its own for good.
    let slow = Device::with_clock_behind_by(60 * 60 * 1000);
    slow.sync
        .sign_in(&url, pin, &ana_name, "correct horse", false)
        .await
        .unwrap();
    slow.sync.sync().await.unwrap();
    tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    let mut a_dozen = eggs.clone();
    a_dozen.checked = true;
    a_dozen.quantity = 12.0;
    bob.db.shopping().save(&a_dozen).unwrap();
    assert_eq!(bob.sync.sync().await.unwrap().pushed, 1);
    let mut three = eggs.clone();
    three.quantity = 3.0;
    slow.db.shopping().save(&three).unwrap();
    let report = slow.sync.sync().await.unwrap();
    assert_eq!((report.pushed, report.pulled), (0, 1));
    assert_eq!(
        slow.db.shopping().list().unwrap(),
        std::slice::from_ref(&a_dozen)
    );
    ana.sync.sync().await.unwrap();
    assert_eq!(ana.db.shopping().list().unwrap(), [a_dozen]);
    // Its next edit of that row is dated after the version it now has, so
    // it wins like anyone else's would.
    slow.db.shopping().save(&three).unwrap();
    assert_eq!(slow.sync.sync().await.unwrap().pushed, 1);
    bob.sync.sync().await.unwrap();
    assert_eq!(bob.db.shopping().list().unwrap(), [three]);

    // Wrong password and bad invite codes are refused with clear errors.
    let stranger = device();
    let err = stranger
        .sync
        .sign_in(&url, pin, &ana_name, "wrong password", false)
        .await
        .unwrap_err();
    assert_eq!(
        err,
        AppError::Unauthorized("wrong username or password".into())
    );

    // Signing out ends the session on the server; signing out everywhere
    // ends the other devices' sessions too.
    bob.sync.sign_out().await.unwrap();
    assert_eq!(bob.sync.sync().await.unwrap_err(), AppError::NotSignedIn);
    phone.sync.sign_out_everywhere().await.unwrap();
    assert_eq!(ana.sync.sync().await.unwrap_err(), AppError::SessionExpired);
    assert_eq!(ana.sync.session().unwrap(), None);
}
