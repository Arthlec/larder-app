# Decisions

Each choice, why it was made, and what was rejected.

## 1. Rust everywhere, Dioxus for the UI

**Why.** One language from business rules to screens. Dioxus builds Android, iOS and desktop from the same code, and the desktop build gives a fast development loop.

**Cost.** Dioxus's mobile support is younger than Flutter's or a native toolkit's. There is no ready-made plugin for scheduled notifications or barcode scanning; those need platform code (see decision 9).

**Rejected.** Tauri 2 (Rust + web UI, mature mobile plugins, but adds TypeScript); Flutter + Rust core (most polished mobile UI, but adds Dart and a bridge).

## 2. Clean architecture in four crates

**Why.** The rules worth protecting (diet checks, matching, expiry, conflict handling) are testable without a database, network or UI, and the compiler enforces that inner crates cannot reach outward. Swapping the UI toolkit or the recipe provider touches one crate.

**Pragmatic exception.** Domain entities derive `serde` traits. Strictly, serialisation is an outer concern; keeping it out would mean a mirror DTO for every entity plus mapping code, for no behavioural gain.

## 3. SQLite on the device, through `rusqlite` (bundled)

**Why.** Embedded, no setup, one file, transactional. The `bundled` feature compiles SQLite into the app, so the same code runs on Android, iOS and desktop without relying on a system library. The data is relational: recipes have ordered ingredients, and synced tables need per-row bookkeeping.

**Rejected.** Key-value stores such as `sled` or `redb` (no relations, no ad-hoc queries); `sqlx` on the device (async machinery with nothing to gain for a local file).

## 4. Online recipes are fetched by the phone, not the server

**Why.** Recipe search then works anywhere with internet, not only when the home server is reachable, and the server stays a small sync service.

**Consequence.** An API key cannot be shipped inside the app, where it could be extracted. So the default provider needs no key, and a Spoonacular key is the user's own, typed in Settings and stored on the device.

## 5. Two providers behind one port

**TheMealDB** is the default: free and keyless, so suggestions work out of the box. Its free API filters by one ingredient at a time, so a search makes one request per pantry ingredient (the six most urgent) and then fetches the most frequent dishes. It has no diet filter.

**Spoonacular** searches by all ingredients at once and flags vegetarian/vegan/gluten-free/dairy-free dishes, but needs a key and has a daily quota.

Neither provider's diet information is trusted alone: the domain re-checks every ingredient against its own catalogue.

## 6. Favourites are full copies

Saving an online recipe stores the whole recipe locally, not a link. It is therefore usable offline and can be synced to the household like a recipe written by hand. Its id is derived from the provider's id, so two people saving the same dish do not create duplicates.

## 7. Sync by row-level "last write wins"

**Why.** Rows are small and independent (one pantry item, one list line). When two people edit the same row at once, keeping the later edit is what people expect, and the logic is simple enough to test exhaustively.

**Cost.** It trusts device clocks. A phone whose clock is far off can overwrite newer changes.

**Rejected.** CRDTs: they solve concurrent edits to shared structures, which a shopping list does not have, at a large cost in complexity.

## 8. A shared contract crate across two repositories

The request and response types of the server's API live in `larder-api-types`, in the server repository, and the app depends on it. If one side changes the API, the other stops compiling.

The app takes the crate as a git dependency pinned to a tag of the server repository (`tag = "v0.1.0"` in `Cargo.toml`). The app then builds from a lone clone, its CI does not need the server, and each app commit records which contract version it was built against. A change on the server side cannot break the app until the app chooses to upgrade.

Upgrading the contract: change `crates/api-types` in the server, push a new tag, bump the tag in the app's `Cargo.toml`, and fix whatever stops compiling. During such work a local, git-ignored `.cargo/config.toml` can patch the dependency to `../larder-server/crates/api-types` (see the README).

**Rejected.** A relative path dependency, the first version: it forced both repositories to be cloned side by side and built the app against whatever server code happened to be there. Publishing the crate to crates.io: too much ceremony for a contract with a single consumer.

## 9. Expiry reminders: Rust plans them, Android delivers them

The "Use soon" list and the tab badge work on every platform. On desktop a system notification is sent when the app starts, once a day.

On Android, reminders must also arrive when the app is closed. The daily background job is written in Kotlin (WorkManager) and does not run any Rust: starting the Dioxus library outside its activity is not something Dioxus supports or documents. Instead, whenever the app is open and the data changes (start-up, edits, sync), Rust computes the reminder text for each of the next 14 days and hands the list to Kotlin, which stores it. The job, at 09:00, shows that day's entry. The diet, expiry rules and wording therefore stay in Rust, with tests, and the Kotlin side only stores and displays text.

**Cost.** Food added on another phone of the household is covered only after this phone's next sync, and nothing is planned beyond 14 days if the app is not opened.

**Rejected.** Loading the Rust library from the job (uncertain start-up, a second copy of the database logic running in the background); `AlarmManager` with exact alarms (needs an extra permission on Android 12+ and is not kept across reboots without more code; WorkManager handles both).

On iOS the notifier is still a stub that reports failure, so the app never claims a reminder was shown when it was not.

## 10. Kotlin through `manganis::ffi`

Dioxus 0.7 lets an app declare a Kotlin class in an `extern "Kotlin"` block; `dx build --android` then copies the Gradle library next to it into the generated project and merges its manifest. That keeps the Kotlin in this repository and needs no fork of the Dioxus templates.

Two workarounds for version 0.7.10, both commented in `crates/app/src/android.rs`:

- The constructor the macro generates looks the class up with `FindClass`, which on a thread started from Rust only sees Android's own classes. The object is created through the activity's class loader instead.
- A `bool` return value generates code that does not compile, so `notifyNow` returns `1` or `0`.

WorkManager is pinned to 2.9.x because dx builds against Android SDK 34 and WorkManager 2.10 requires 35.

## 11. `reqwest` 0.12 with rustls

rustls avoids cross-compiling OpenSSL for Android, and version 0.12 bundles its own root certificates, which avoids depending on the platform certificate store through JNI.

## 12. English only, for now

All user-facing text lives in the UI crate (plus a few labels on domain enums), so adding translations later does not touch the business rules.

## 13. No Python

Python was a stated preference "where relevant". Once the server moved to Rust it had no natural place, and adding it only to have it would have meant a second toolchain for no benefit.

## 14. MIT license

Chosen by the project owner.
