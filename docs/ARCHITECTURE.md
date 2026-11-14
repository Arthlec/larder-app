# Architecture

Larder follows clean architecture: business rules in the centre, technology at the edges, and dependencies that only point inward.

```
            ┌──────────────────────────────────────────────┐
            │ app (Dioxus UI + composition root)           │
            │  ┌────────────────────────────────────────┐  │
            │  │ infrastructure (SQLite, HTTP, notifier) │  │
            │  │  ┌──────────────────────────────────┐  │  │
            │  │  │ application (use cases + ports)  │  │  │
            │  │  │  ┌────────────────────────────┐  │  │  │
            │  │  │  │ domain (entities + rules)  │  │  │  │
            │  │  │  └────────────────────────────┘  │  │  │
            │  │  └──────────────────────────────────┘  │  │
            │  └────────────────────────────────────────┘  │
            └──────────────────────────────────────────────┘
```

The compiler enforces the direction: `domain` has no dependency on the other crates, `application` depends only on `domain`, and so on.

## domain

Pure Rust, no IO. Its only dependencies are `chrono` (dates), `uuid` (ids), `serde` (so entities can be stored and synced without a parallel set of DTOs) and `thiserror`.

| Module | Responsibility |
|---|---|
| `diet` | `Diet`, `Exclusion`, `DietProfile`, and `DietCheck` (`Compatible` / `Unverified` / `Incompatible`) |
| `food` | `FoodCategory` (with default shelf lives), `StorageLocation`, `Unit` |
| `catalogue` | Bundled ingredient list with aliases; turns free text ("2 large Tomatoes, chopped") into a comparable key and knows each ingredient's category and allergens |
| `expiry` | `ExpiryStatus`: fresh, expiring soon, expired |
| `pantry`, `shopping`, `recipe` | The entities and their validation |
| `matcher` | `recommend`: ranks recipes against the pantry into "ready" and "almost" |

The matcher is the heart of the app. It is one function used for online and offline recipes alike, so both are ranked by the same rules:

1. Recipes incompatible with the diet profile are dropped.
2. Expired pantry items do not count; staples (salt, water, ...) always count.
3. Recipes with nothing missing go to *ready*; those missing at most `max_missing` go to *almost*; the rest are dropped.
4. Each group is sorted by fewest missing, then by most soon-to-expire items used, then by title.

## application

Use cases, grouped in services, and the **ports** they need (`ports.rs`):

| Port | Purpose | Adapter |
|---|---|---|
| `Repository<T>` | Local storage of pantry items, shopping lines, offline recipes | `SqliteRepo<T>` |
| `SettingsRepository` | Per-device settings | `SqliteSettings` |
| `Clock` | Today's date | `SystemClock` |
| `Notifier` | System notification now | `SystemNotifier` (desktop), `AndroidNotifier` (app crate) |
| `ReminderScheduler` | Background delivery of planned reminders | `NoopScheduler` (desktop, iOS), `AndroidScheduler` (app crate) |
| `RecipeCatalog` / `CatalogSelector` | Online recipe search | `MealDbCatalog`, `SpoonacularCatalog`, `ProviderSelector` |
| `SyncStore` | Local side of sync | `SqliteSyncStore` |
| `ServerGateway` | Household server | `HttpServerGateway` |

Services: `SettingsService`, `PantryService`, `ShoppingService`, `RecipeService`, `ReminderService`, `SyncService`. Each is tested with in-memory fakes of the ports (`testing.rs`), without any database or network.

Notable behaviours decided here rather than in the UI:

- `RecipeService::recommend` degrades to offline recipes when the provider fails, and says so in its result instead of returning an error.
- An online result that is already saved as a favourite is shown once, as the offline copy.
- `ReminderService` sends at most one reminder a day and only records it once the notification succeeded. `plan(days)` computes the text each coming day would show from the current pantry; `reschedule()` hands the next 14 days to the platform scheduler.
- `SyncService` pushes in batches and marks each batch as sent immediately, so an interrupted sync does not resend everything.

## infrastructure

- **`sqlite`** — one SQLite file. Synced tables carry `updated_at`, `deleted` (tombstone) and `dirty` (not yet sent) next to the entity columns; the application layer never sees them. Schema changes go through numbered migrations.
- **`recipes`** — the two providers. Both return candidate recipes only; ranking is the domain's job. Responses are cached in SQLite for a day.
- **`server`** — HTTP client for `larder-server`, using the request/response types of the shared `larder-api-types` crate.
- **`http`** — a one-method `HttpGet` trait so the providers can be tested against recorded responses.
- **`notifier`** — desktop notifications; a stub that reports failure on iOS.
- **`scheduler`** — `NoopScheduler` and `plan_json`, the JSON format the Android worker reads (pinned by a test).

## app

`services.rs` is the composition root: the only place that names concrete adapters and passes them to the use cases. The UI modules (`ui/`) call services and render; they contain no business rules.

`android.rs` (Android only) bridges to the Kotlin library in `android/`, which `dx build --android` bundles into the APK as a Gradle module: `LarderReminders` stores the plan and schedules a daily WorkManager job; `ReminderWorker` shows the day's entry at 09:00 without starting Rust.

Screens re-read their data when a global revision counter changes, which every successful write bumps. Reads are synchronous SQLite calls, fast enough at household scale to run during rendering.

## Sync model

Each entity has a UUID (v7 for local entities, v5 derived from the provider id for online recipes, so the same favourite has the same id on every device).

- A local write stamps `updated_at` and sets `dirty`.
- **Push:** dirty rows are sent; the server keeps a row only if it is newer than what it has.
- **Pull:** the server returns rows changed since the device's cursor; the device applies a row only if it is newer than its own copy.
- Deletions are tombstones and travel the same way.

Joining a household (or signing in on a device that has one) marks all local rows dirty and rewinds the cursor, so existing data is merged in both directions.
