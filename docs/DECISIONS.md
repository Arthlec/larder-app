# Decisions

Each choice, why it was made, and what was rejected.

## 1. Rust everywhere, Dioxus for the UI

**Why.** One language from business rules to screens. Dioxus builds Android, iOS and desktop from the same code, and the desktop build gives a fast development loop.

**Cost.** Dioxus's mobile support is younger than Flutter's or a native toolkit's. There is no ready-made plugin for scheduled notifications or barcode scanning; those need platform code (see decision 9).

**Rejected.** Tauri 2 (Rust + web UI, mature mobile plugins, but adds TypeScript); Flutter + Rust core (most polished mobile UI, but adds Dart and a bridge).

## 2. Clean architecture in four crates

**Why.** The rules worth protecting (diet checks, matching, expiry, conflict handling) are testable without a database, network or UI, and the compiler enforces that inner crates cannot reach outward. Swapping the UI toolkit or the recipe provider touches one crate.

**Pragmatic exception.** Domain entities derive `serde` traits. Strictly, serialisation is an outer concern; keeping it out would mean a mirror DTO for every entity plus mapping code, for no behavioural gain.

## 3. SQLite on the device, encrypted with SQLCipher, through `rusqlite`

**Why SQLite.** Embedded, no setup, one file, transactional. The data is relational: recipes have ordered ingredients, and synced tables need per-row bookkeeping.

**Why encrypted.** The file holds the household's data, the session token for the server and the user's Spoonacular key. Android keeps an app's files private, but a rooted phone, a forensic copy or a backup can still read them. With SQLCipher the file is AES-256 encrypted page by page, and its key is kept elsewhere (decision 16).

`rusqlite` with `bundled-sqlcipher-vendored-openssl` compiles SQLCipher and the OpenSSL cipher code it relies on into the app, so the same code runs on Android, iOS and desktop without a system library. That is the one place OpenSSL is used; network traffic stays on rustls (decision 11).

**Rejected.** Key-value stores such as `sled` or `redb` (no relations, no ad-hoc queries); `sqlx` on the device (async machinery with nothing to gain for a local file); encrypting only the sensitive columns (the token, the API key) instead of the whole file: less to build, but what is in a household's fridge is personal too.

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

**Cost.** It trusts device clocks. A phone whose clock is far off can overwrite newer changes. Three things bound the damage: a local edit is always dated after the version it replaces, so a slow clock does not make an edit lose against what the device has already seen; the server dates no record more than a day ahead of its own clock; and a device whose edit lost is given the winning version in the answer to its push, so every device ends with the same data. In the first version a losing device kept its own version for good.

**A record the app cannot read** (written by a newer version: a new unit, a new field value) is left aside and counted, and the user is told. It is not fetched again by itself after an update of the app; signing out and in again fetches everything.

**Rejected.** CRDTs: they solve concurrent edits to shared structures, which a shopping list does not have, at a large cost in complexity.

## 8. A shared contract crate across two repositories

The request and response types of the server's API live in `larder-api-types`, in the server repository, and the app depends on it. If one side changes the API, the other stops compiling.

The app takes the crate as a git dependency pinned to a tag of the server repository (`tag = "v0.2.0"` in `Cargo.toml`). The app then builds from a lone clone, its CI does not need the server, and each app commit records which contract version it was built against. A change on the server side cannot break the app until the app chooses to upgrade.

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

rustls (with the ring cryptography) avoids cross-compiling OpenSSL's TLS for Android, and the public root certificates are bundled (`webpki-roots`), which avoids reaching the platform certificate store through JNI. Requests to the household server use a rustls configuration of the app's own (`use_preconfigured_tls`) to pin the server's certificate (decision 15). Every client is HTTPS-only.

## 12. English only, for now

All user-facing text lives in the UI crate (plus a few labels on domain enums), so adding translations later does not touch the business rules.

## 13. No Python

Python was a stated preference "where relevant". Once the server moved to Rust it had no natural place, and adding it only to have it would have meant a second toolchain for no benefit.

## 14. MIT license

Chosen by the project owner.

## 15. HTTPS to the household server, with the certificate pinned

The server only speaks HTTPS and, having no domain name on a home network, uses a certificate it made itself. No public authority can vouch for that certificate, so the app asks the user instead, once:

1. On **Sign in**, the app first opens a TLS connection only to read the certificate, and closes it before sending anything.
2. If a public authority vouches for it (a server behind a real domain), sign-in goes ahead. Otherwise the app shows its SHA-256 fingerprint and asks the user to compare it with the one the server prints at start-up.
3. Once confirmed, the fingerprint is stored with the session. From then on the app accepts exactly that certificate from the server, and nothing else, not even a certificate a public authority vouches for. The TLS handshake is still verified against the pinned certificate's key, so only the server holding it can answer.

A changed certificate is reported as such ("someone may be intercepting the connection") rather than as a network error. `http://` addresses are refused before anything is sent.

**Cost.** The protection rests on the first comparison: if someone intercepted the very first connection and the user did not compare the fingerprint, the app would pin the attacker's certificate. The fingerprint is shown in groups of four to make the comparison practical.

**Rejected.** Trusting any certificate (encryption without authentication: anyone on the Wi-Fi could stand in the middle). Asking users to install a private certificate authority on their phones (more steps, and Android apps do not trust user-installed authorities by default).

## 16. Where the database key lives

The 256-bit database key is random and is never derived from a password: the user is not asked for anything.

- **Android**: the key is stored encrypted (AES-256-GCM) in the app's private preferences, with a key that lives in the Android Keystore and cannot be extracted from the phone (in secure hardware where the phone has it). Code in Kotlin (`LarderKeys`), next to the reminders plugin. A copy of the app's files is useless on another device.
- **Desktop**: the operating system's keychain (Secret Service on Linux, Keychain on macOS, Credential Manager on Windows). Without a keychain (a Linux session without GNOME Keyring or KWallet), a key file `~/.config/larder/db.key` readable only by the user, outside the data directory, with a warning. `LARDER_KEY_FILE` forces a key file.

Backups are turned off in the Android manifest (`allowBackup="false"`), so the files do not go to cloud or `adb` backups at all.

**If the key is lost** (data restored on another phone, Keystore reset, a database from before encryption), the unreadable file is renamed `larder.db.unreadable-<time>` (an earlier one is never replaced), the app starts empty and says so. Anything shared with the household comes back by signing in again; what was only on this device is lost.

**A key store that fails is not a lost key.** A keychain that is locked, or an Android Keystore that is not ready, would otherwise look the same as a lost key and get the database set aside for nothing. So a new key is made only when the old one is certainly gone: on Android when the Keystore no longer holds the wrapping key or it no longer fits the stored key, on desktop when no database exists yet. In every other case the app stops with a message and changes nothing.

**Rejected.** A password typed at each start (safer against someone holding the unlocked phone, but nobody wants that for a shopping list); the key in the same directory as the database on Android (would protect nothing).
