# CLAUDE.md

This file provides guidance to Claude Code (claude.ai/code) when working with code in this repository.

Larder is a kitchen app (pantry, shopping list, expiry reminders, dish suggestions) written in Rust with Dioxus 0.7. It targets Android first, also builds for desktop, and is kept open for iOS. Household sync goes through the server in the sibling repository `../larder-server`, and both are developed together (see [Working with larder-server](#working-with-larder-server)).

`README.md` (status, known limits, Android checklist), `docs/ARCHITECTURE.md` (layers, ports, sync model) and `docs/DECISIONS.md` (why each technology, what was rejected) are detailed and current. Read the relevant one before changing behaviour in that area, and update it when the change makes it wrong. The README's Status table separates what has been verified from what has only been built. Keep that distinction when you update it.

## Commands

CI (`.github/workflows/ci.yml`) runs these three. Run them before calling work done:

```sh
cargo fmt --all --check
cargo clippy --workspace --all-targets --no-default-features --locked -- -D warnings
cargo test --workspace --no-default-features --locked
```

`--no-default-features` builds the `larder` app crate without a renderer, so no system WebView library is needed. The first build compiles SQLCipher and vendored OpenSSL from source, which needs `perl` and `make`.

Single crate or single test (crate names: `larder-domain`, `larder-application`, `larder-infrastructure`, `larder`):

```sh
cargo test -p larder-domain matcher::            # tests whose path contains "matcher::"
cargo test -p larder-application -- --exact sync::tests::<name>
```

Ignored tests (need the network):

```sh
cargo test -p larder-infrastructure -- --ignored live      # live TheMealDB; the weekly scheduled job uses this filter, so keep "live" in such test names
LARDER_TEST_SERVER=https://127.0.0.1:8080 \
  cargo test -p larder-infrastructure --test server_e2e -- --ignored   # needs a running larder-server
```

Run the desktop app, optionally with demo data:

```sh
cargo run -p larder-infrastructure --example seed -- /tmp/larder-demo
LARDER_DATA_DIR=/tmp/larder-demo cargo run -p larder
LARDER_START_TAB=shopping|recipes|saved|settings cargo run -p larder   # open on a given screen
```

`LARDER_KEY_FILE` forces a file-based database key instead of the OS keychain.

Android: `cd crates/app && JAVA_HOME=/path/to/jdk-21 dx build --android --target aarch64-linux-android` (needs dioxus-cli 0.7.10, the Android SDK and NDK, and JDK 21, because Gradle rejects newer Java). The release APK has passed the README checklist on an Android 14 arm64 emulator (README → Android says how to start one), not yet on a real phone.

Signed release APK for a GitHub release: `scripts/android-release.sh` (macOS only, because it reads the keystore password from the Keychain). It writes `dist/larder-<version>.apk`. See README → Release APK for the signing key, which must never change.

## Architecture

Clean architecture in four crates. Dependencies point inward only, and the crate graph enforces it:

- `crates/domain`: entities and pure rules, no IO. `matcher::recommend` ranks online and offline recipes by the same rules. `catalogue` normalises free-text ingredient names and knows each ingredient's category and allergens. Entities derive `serde` on purpose (DECISIONS §2), so do not add mirror DTOs.
- `crates/application`: use-case services (`PantryService`, `ShoppingService`, `RecipeService`, `ReminderService`, `SyncService`, `SettingsService`) and the port traits in `ports.rs`. Services are unit-tested against in-memory fakes in `testing.rs` (`MemRepo`, `FixedClock`, `day(n)`), with no database or network. Behaviour such as offline fallback, once-a-day reminders and session-expiry rules is decided here, not in the UI.
- `crates/infrastructure`: adapters for the ports. These are SQLCipher storage (`sqlite/`), the recipe providers (`recipes/`, TheMealDB and Spoonacular), the household-server client (`server.rs`), certificate pinning (`tls.rs`), database-key storage (`db_key.rs`), notifications and the scheduler.
- `crates/app` (package `larder`): Dioxus UI plus the composition root.

### Cross-cutting things to know

- **Composition root:** `crates/app/src/services.rs` is the only place that names concrete adapters. It picks platform adapters with `#[cfg(target_os = "android")]`. The UI reaches the services through the global `svc()`.
- **UI refresh:** screens subscribe with `let _ = REV();` and read synchronously from SQLite while rendering. Run a write through `ui::run(result)`, which bumps `REV` on success or shows the error as a notice. A new screen or write must follow this pattern, or it will not refresh. Background sync is serialised in `ui::sync_in_background`.
- **Schema changes:** add a new entry to `MIGRATIONS` in `infrastructure/src/sqlite/migrations.rs`. Never edit an existing entry. Synced tables carry `updated_at`, `deleted` (tombstone) and `dirty` columns that the application layer never sees.
- **Sync:** row-level last-write-wins with UUIDs. Local ids are v7. Online recipes use v5 ids from `"<provider>:<id>"` (`id_for_external`), so a favourite has the same id on every device. Read the sync model in ARCHITECTURE.md before touching `application/src/sync.rs` or `sqlite/sync.rs`: the cursor, push-answer and restored-server rules are subtle.
- **Testing adapters:** the recipe providers go through the one-method `HttpGet` trait and are tested against recorded JSON in `crates/infrastructure/tests/fixtures/`. The server client is tested with `wiremock` and `rcgen`-generated certificates.
- **Android-only code:** `crates/app/src/android.rs` and the Kotlin in `crates/app/android/` (WorkManager reminders, Keystore-wrapped database key) do not compile on desktop. Only the `android` CI job checks the Rust part, with `cargo clippy -p larder --no-default-features --features mobile --target aarch64-linux-android` and the NDK toolchain env vars. Rust plans the reminder texts 14 days ahead. Kotlin only stores and shows them, and runs no Rust. Kotlin classes that Rust creates through JNI (`LarderKeys`, `LarderReminders`) must stay `@Keep`: the release build runs R8, which otherwise removes them, and the app then fails at start-up with `loadClass: JavaException` (that was 0.1.0). The debug build does not shrink, so only a release build shows this; `scripts/android-release.sh` checks the classes are in the APK. `android.rs` contains documented workarounds for Dioxus 0.7.10. WorkManager is pinned to 2.9.x because dx builds against SDK 34.
- **Networking:** reqwest with rustls and bundled `webpki-roots`. Every client is HTTPS-only. OpenSSL is used only inside SQLCipher.
- **Text:** user-facing strings live in the UI crate, apart from a few labels on domain enums. The app is English only.

## Working with larder-server

- **Contract versioning:** the request and response types come from `larder-api-types` (`crates/api-types` in the server repo). It is a git dependency pinned to a server tag in the root `Cargo.toml` (`v0.3.0` at the time of writing). Server tags are `v` plus the server's workspace version. To change the contract:
  1. Change it in `../larder-server`.
  2. Bump the server's version, then tag and push.
  3. Bump the tag here and fix whatever stops compiling.

  During the work, a git-ignored `.cargo/config.toml` `[patch]` that points to `../larder-server/crates/api-types` builds against the local copy (see README). While it is active, Cargo rewrites `Cargo.lock` to the local path, so do not commit `Cargo.lock` then.
- **Compatibility:** phones and servers are upgraded independently. New contract fields get `#[serde(default)]` and a doc line "Absent from servers before X.Y.Z", and the app must cope with the default from an older server. `api::EntityKind` has no catch-all variant, and `HttpServerGateway` deserializes a pull response as a whole. A new kind would therefore make older apps fail every pull that contains one. A new synced entity needs:
  - a migration and a sync store here;
  - the mappings in `infrastructure/src/server.rs`;
  - `RecordKind` and the route mappings in the server.
- **Server side of sync:** the server stores payloads as opaque JSON, so new fields on an existing entity need no server change. It keeps a pushed record only if its `updated_at` is strictly newer, and dates records at most a day ahead of its own clock. It answers a push with the versions it did not keep as sent, and numbers changes (`seq`) under a database name (`generation`). Its `docs/DECISIONS.md` §5 has the details. The app's push batches (200 records, 4 MiB) must stay within the server's limits (1000 records, 16 MiB).
- **End-to-end check:** start `cargo run -p larder-server` in `../larder-server`, then run the `server_e2e` command under Commands.
