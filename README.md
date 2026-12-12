# Larder

A kitchen app: keep a shopping list, track what is in your fridge and cupboards, get warned before food expires, and get dish suggestions based on what you have.

Written entirely in Rust with [Dioxus](https://dioxuslabs.com). Targets Android first; the same code builds for desktop and is kept open for iOS.

This is the app. Household sharing needs the companion server, [`larder-server`](https://github.com/Arthlec/larder-server), which is a separate repository.

## What it does

- **Diet first.** On first launch the app asks which diet you follow (omnivore, pescatarian, vegetarian, vegan) and what you avoid (gluten, lactose, nuts, eggs, shellfish). Every suggestion respects it.
- **Pantry.** List what you have, grouped by where it is (fridge, freezer, pantry, or your own places) or by type of food. Typing a name pre-fills the type, the usual place and a typical expiry date.
- **Expiry reminders.** Items expired or about to expire are shown at the top of the pantry, counted on the tab, and announced once a day by a system notification: at 09:00 on Android even when the app is closed, at start-up on desktop (see [Status](#status)).
- **Shopping list.** Adding the same ingredient twice merges the lines. Marking a line as bought moves it to the pantry with a default expiry date.
- **Dish suggestions**, in two groups: *Ready to cook* (you have everything) then *Missing a few ingredients* (with the list, and a button to add them to the shopping list). Dishes that use food about to expire come first.
- **Online and offline recipes.** Suggestions mix online recipes with the ones stored on your device. Every recipe carries a badge: `Online`, `Offline · My recipe` or `Offline · Favourite`. You can write your own recipes and save online ones as favourites; both work without internet.
- **Household sync.** Pantry, shopping list, your recipes and favourites are shared with the people you live with through your own server. The diet stays personal to each device.
- **Private by default.** Data on the phone is stored encrypted (SQLCipher, key in the Android Keystore or the computer's keychain) and is excluded from backups. The connection to your server is HTTPS only; the first time, you check the server's certificate fingerprint, and from then on the app refuses any other certificate.

## Status

| Part | State |
|---|---|
| Domain, use cases, storage, recipe providers, sync client | Done, covered by automated tests |
| Sync against a real server | Verified end to end with two simulated devices, over HTTPS with the certificate pinned: wrong and missing pins are refused, sign-out ends the session on the server, a device with its clock an hour behind ends with the same data as the others |
| Database encryption | Verified on desktop: the file has no readable header or content, a wrong key is refused, an unreadable file is set aside. On Android, verified on an Android 14 arm64 emulator with the 0.1.1 release APK: the key comes from the Keystore and the file has no readable header. Not yet tried on a real phone, whose Keystore is in secure hardware rather than software |
| TheMealDB provider | Verified against the live API |
| Spoonacular provider | Written from the API documentation, tested with hand-written responses only: not yet tried with a real key |
| UI on desktop | Runs. Every screen was checked visually with demo data; buttons and forms have not been clicked through yet |
| Android build | The signed release APK (arm64, `scripts/android-release.sh`, published as a GitHub pre-release) runs on an Android 14 arm64 emulator: the 0.1.1 APK passed the whole checklist under [Android](#android), including sync with a local server. 0.1.0 did not start on a phone, because the release build's code shrinker had removed the Kotlin classes Rust calls; they are now marked `@Keep` and the script checks they are in the APK. Not yet run on a real phone |
| Notifications on desktop | Verified: shown at start-up, once a day |
| Notifications on Android | Verified on an Android 14 emulator: the permission prompt, the reminder on launch (once a day), the daily WorkManager reminder with the app closed (forced, with the clock moved to the next day) and opening the app from it. How a real phone's battery saving delays the daily reminder is not yet known |
| Notifications on iOS | Not implemented; the in-app "Use soon" list and tab badge work everywhere |

## Run it

The app builds on its own. The server's API contract crate, `larder-api-types`, is fetched by Cargo from a tagged release of [`larder-server`](https://github.com/Arthlec/larder-server) (see `Cargo.toml`).

To work on the contract and the app at the same time, clone both repositories side by side and create an uncommitted `.cargo/config.toml` in this repo (it is git-ignored):

```toml
[patch."https://github.com/Arthlec/larder-server"]
larder-api-types = { path = "../larder-server/crates/api-types" }
```

While this override is active, Cargo rewrites `Cargo.lock` to point at the local copy: do not commit `Cargo.lock` then. When the contract change is done, tag the server, update the tag in `Cargo.toml`, and remove the override.

### Tests

```sh
cargo test --workspace --no-default-features
```

`--no-default-features` builds the UI without a renderer, so no system WebView library is needed. Two tests are skipped by default because they need the network:

```sh
# Live TheMealDB search
cargo test -p larder-infrastructure -- --ignored live

# Two devices syncing through a running larder-server (HTTPS; the test
# pins the certificate the server shows)
LARDER_TEST_SERVER=https://127.0.0.1:8080 \
  cargo test -p larder-infrastructure --test server_e2e -- --ignored
```

### Desktop

Needs the system WebView. On Arch Linux: `sudo pacman -S webkit2gtk-4.1 xdotool`. On Debian/Ubuntu: `sudo apt install libwebkit2gtk-4.1-dev libxdo-dev`.

```sh
cargo run -p larder
```

Data is stored encrypted in `~/.local/share/larder/larder.db` (override with `LARDER_DATA_DIR`). The key is in the system keychain (GNOME Keyring or KWallet on Linux), under "larder"; without one, in `~/.config/larder/db.key` (override with `LARDER_KEY_FILE`). A database from before encryption cannot be read: it is set aside as `larder.db.unreadable-<time>` and the app starts empty. If the keychain cannot be reached while a database exists, the app stops with a message and changes nothing.

To sync, start [`larder-server`](https://github.com/Arthlec/larder-server), then in **Settings → Household sync** enter `https://<address>:8080`. The app shows the server's certificate fingerprint: compare it with the one the server printed at start-up before tapping **Trust and continue**.

### Android

A debug APK builds with these steps:

```sh
cargo install dioxus-cli --version 0.7.10 --locked   # the version src/android.rs works around
rustup target add aarch64-linux-android armv7-linux-androideabi x86_64-linux-android
# Install the Android SDK and NDK, then set ANDROID_HOME and ANDROID_NDK_HOME
cd crates/app
JAVA_HOME=/path/to/jdk-21 dx build --android --target aarch64-linux-android
```

The Kotlin part of the app (expiry reminders, database key) is in `crates/app/android/`; `dx` bundles it automatically. A Kotlin class that only Rust uses must be marked `@Keep`, or the release build's code shrinker removes it and the app cannot start. Building also compiles SQLCipher and OpenSSL's cipher code for the phone, which needs `perl` and `make`.

To try an APK without a phone, an emulator works on an arm64 Mac: `sdkmanager "emulator" "system-images;android-34;google_apis;arm64-v8a"`, `avdmanager create avd -n larder-test -k "system-images;android-34;google_apis;arm64-v8a" -d pixel_7`, then `$ANDROID_HOME/emulator/emulator -avd larder-test` and `adb install dist/larder-<version>.apk`. The release APK is not debuggable, so `run-as` (checklist item 2) is refused; on this `google_apis` image, `adb root` gives access to `/data/data/com.larder.app/files/` instead.

#### Release APK

```sh
scripts/android-release.sh
```

builds a signed release APK for arm64 phones into `dist/larder-<version>.apk`, the file attached to each [GitHub release](https://github.com/Arthlec/larder-app/releases). On macOS with Homebrew the toolchain above installs with `brew install openjdk@21`, `brew install --cask android-commandlinetools` and `sdkmanager "platform-tools" "platforms;android-34" "build-tools;34.0.0" "ndk;29.0.14206865"`; the script finds them there (override with `JAVA_HOME`, `ANDROID_HOME`, `ANDROID_NDK_HOME`).

It signs with the keystore `~/.android/larder-release.jks` (override with `LARDER_KEYSTORE`), key alias `larder`, whose password is in the macOS Keychain under `larder-android-keystore`. **Keep a backup of the keystore and its password**: a phone installs an update only if it is signed with the same key, so without them updating means uninstalling, which deletes whatever the phone had not synced to a household server.

For each update, first raise `version` in the root `Cargo.toml`. It becomes the version name the phone shows. The version code stays 1: dx 0.7.10's Gradle template fixes it. Android refuses only a lower version code, so an update still installs over the previous version.

To install a release, open its page on the phone, download the APK and allow the browser to install unknown apps when Android asks.

Things to check on the first run on a phone:

1. The app starts and keeps its data across restarts (the database path in `crates/app/src/services.rs` assumes the app's private files directory for the identifier in `Dioxus.toml`). This also checks the database key: it comes from the Android Keystore through `LarderKeys`, called before the UI starts. If it fails, `adb logcat -s LarderKeys` says why.
2. The database is encrypted: `adb shell run-as com.larder.app head -c 16 files/larder.db` must not print `SQLite format 3`.
3. Sync over HTTPS: signing in shows the server's fingerprint, and it matches the server's start-up line.
4. Online recipes load (`INTERNET` permission).
5. On Android 13 or later, the app asks for permission to show notifications on first launch.
6. With food expiring within the reminder lead time, a "Food to use soon" notification appears on launch, and only once that day.
7. With the app closed, a reminder appears the next day around 09:00 (WorkManager may delay it a little to save battery). Quicker check: find the job id with `adb shell dumpsys jobscheduler | grep com.larder.app`, then force it with `adb shell cmd jobscheduler run -f com.larder.app <id>`.
8. Tapping the notification opens the app.

## Architecture

Clean architecture in four crates; dependencies only point inward.

```
crates/
├── domain/          Entities and rules. No IO.            (diet, catalogue, expiry, matcher)
├── application/     Use cases + ports (traits).           depends on: domain
├── infrastructure/  Adapters: SQLCipher, HTTPS, notifications. depends on: application, domain
└── app/             Dioxus UI + composition root.          depends on: all
```

See [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) for how the pieces fit and [docs/DECISIONS.md](docs/DECISIONS.md) for why each technology was chosen.

## Known limits

- Suggestions compare ingredient *presence*, not quantities: having one egg counts as having eggs.
- Ingredient names are matched through a bundled catalogue of about 160 common ingredients with aliases. An ingredient the catalogue does not know still matches by name, but its diet compatibility cannot be checked; such recipes are flagged rather than hidden.
- On Android, background reminders are planned 14 days ahead from what this phone knows. Food added on another phone of the household is covered after this phone's next sync; if the app is not opened for 14 days, reminders stop.
- Sync resolves conflicts by "last write wins" using each device's clock. A device with a badly wrong clock can win or lose conflicts it should not; every device still ends with the same data.
- Items written by a newer version of the app that this one cannot read are left aside (the app says how many). After updating the app, sign out and in again to fetch them.
- Deleted items are kept as hidden markers for sync and never purged.
- On Android the daily reminder is scheduled every 24 hours from 09:00, so it moves by an hour when the clocks change, until the app is opened again.
- Signing out leaves the data on the device; the next account signed in on it sends that data to its own household.
- The server's certificate is trusted on first use: the fingerprint check at the first sign-in is what protects against someone intercepting the connection. Skipping it defeats the protection.
- Losing the database key (restoring the app's files on another phone, resetting the Android Keystore) makes local data unreadable. What was shared with the household comes back by signing in again.

## Roadmap

Done:

- [x] Diet onboarding and exclusions
- [x] Pantry by location and by food type, with suggested expiry dates
- [x] Expiry list, tab badge, daily desktop notification
- [x] Background expiry notifications on Android (WorkManager), built but not yet run on a device
- [x] Shopping list; bought items move to the pantry
- [x] Two-tier dish suggestions favouring food about to expire
- [x] Online recipes (TheMealDB, Spoonacular) with offline own recipes and favourites, clearly badged
- [x] Add a dish's missing ingredients to the shopping list
- [x] Household sync through `larder-server`, over HTTPS with the server's certificate pinned
- [x] Encrypted local database, excluded from backups
- [x] Sign out of one device or all of them

Next:

- [ ] Click through every flow on desktop
- [ ] Run the APK on a real phone and go through the checklist under [Android](#android) (done on an emulator)
- [ ] Expiry notifications on iOS
- [ ] Choose the reminder time in Settings (fixed at 09:00 on Android)
- [ ] Try the Spoonacular provider with a real key

Ideas for later:

- [ ] Barcode scanning to add items (Open Food Facts)
- [ ] Weekly meal planner that generates the shopping list
- [ ] Quantity-aware matching and portion scaling
- [ ] Food-waste statistics (what expired, how often)
- [ ] Automatic restocking: put staples on the list when they run low
- [ ] Nutrition information per dish
- [ ] Import a receipt photo into the pantry
- [ ] Shopping list ordered by shop aisle
- [ ] Home-screen widget with what expires soon
- [ ] "Invent a dish from my fridge" using an AI model
- [ ] More languages (strings are in the UI crate only, ready to be extracted)
- [ ] Larger, editable ingredient catalogue

## License

[MIT](LICENSE)
