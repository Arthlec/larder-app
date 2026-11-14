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

For now the dependency is a relative path (`../larder-server/crates/api-types`), so both repositories must be cloned side by side. Once the server is on GitHub it can become a git dependency.

## 9. Expiry reminders: in-app first, system notification where available

The "Use soon" list and the tab badge work on every platform. A system notification is sent once a day on desktop. On Android and iOS the notifier is a stub that reports failure, so the app never claims a reminder was shown when it was not. Background reminders on Android need a WorkManager job written in Kotlin and are on the roadmap.

## 10. `reqwest` 0.12 with rustls

rustls avoids cross-compiling OpenSSL for Android, and version 0.12 bundles its own root certificates, which avoids depending on the platform certificate store through JNI.

## 11. English only, for now

All user-facing text lives in the UI crate (plus a few labels on domain enums), so adding translations later does not touch the business rules.

## 12. No Python

Python was a stated preference "where relevant". Once the server moved to Rust it had no natural place, and adding it only to have it would have meant a second toolchain for no benefit.

## 13. MIT license

Chosen by the project owner.
