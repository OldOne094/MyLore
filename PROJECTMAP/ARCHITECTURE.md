# MyLore — System Architecture

> Phase 0 · Initial Architecture Proposal · August 2026
> Companion: `DOMAIN_MODEL.md`, `DATABASE.md`, `API_PROVIDERS.md`, `UX_RESEARCH.md`, `DECISIONS.md`

---

## 1. Layering

```
┌────────────────────────────────────────────────────────────────┐
│ PRESENTATION  React SPA (Tauri WebView)                         │
│   components · pages · stores(UI) · i18n · design system        │
│   ✗ NO business logic, ✗ NO raw SQL                             │
├────────────────────────────────────────────────────────────────┤
│ IPC boundary  typed Tauri commands + events (strict TS types)   │
├────────────────────────────────────────────────────────────────┤
│ APPLICATION   Rust · use-cases / services (domain orchestration)│
│   MediaService · TrackingService · ImportService · BackupService│
│   ProviderCoordinator · SearchService · StatsService            │
├────────────────────────────────────────────────────────────────┤
│ DOMAIN        Rust · entities, value objects, invariants        │
│   (pure, no I/O — unit-testable without DB/network)             │
├────────────────────────────────────────────────────────────────┤
│ INFRASTRUCTURE Rust                                             │
│   repositories (sqlx) · SQLite · providers/http (reqwest) ·     │
│   image cache · fs (backups) · keyring · logging                │
└────────────────────────────────────────────────────────────────┘
```

Rules:
- Dependencies point **downward only**. Presentation → Application → Domain ← Infrastructure
  (repositories implement domain ports; domain never imports sqlx/http).
- The DB is replaceable; providers are addable; UI cannot bypass Application.
- No `MediaService.ts` god-files: one Rust module per bounded responsibility, small TypeScript
  modules on the frontend that only translate UI intent into commands.

---

## 2. What lives where (Tauri 2 split)

| Concern | Where | Why |
|---------|-------|-----|
| Business rules, invariants, merges, dedup scoring, stats math | **Rust (Domain/Application)** | testable, fast, single source of truth |
| SQL & transactions | **Rust repositories (sqlx)** | one access path, no SQL in UI |
| Provider HTTP, rate limiting, retries, image downloads | **Rust** | keys never reach the webview; CORS-free; cancelable via Tokio |
| Backup/restore, file archives, migrations | **Rust** | native fs + SQLite control |
| Rendering, layout, animations, forms, search-as-you-type UX | **TS React** | webview is the UI layer |
| UI state (theme, dialogs, routing, selections) | **TS (Zustand)** | ephemeral, not persisted as truth |
| Cached query results | **TS (TanStack Query)** | mirror of domain data shown to user |

Background/long-running work (import, sync, backup) runs as **Tokio tasks** that emit progress
events to the webview (`app.emit("task:progress", …)`); the UI never awaits a blocking command.

## 3. Frontend architecture

**Stack (chosen in `DECISIONS.md`, ADR-003):**
- React 18/19 + Vite + TypeScript strict.
- TanStack Query v5 — remote/domain state over IPC commands (caching, invalidation, optimistic updates).
- Zustand — global *UI* state only (never sync server state into it — two sources of truth).
- React Hook Form + Zod — forms & validation (Add Media, Settings, Import preview, Merge).
- React Router v7 — routing (desktop shell; no SSR concerns).
- TanStack Virtual — virtualization for 10k+ rows.
- Radix UI primitives (headless, RTL-aware) + Tailwind CSS + design tokens (see `DESIGN_SYSTEM.md`).
- i18n: `i18next` (ICU messages, RTL via `dir` attribute + logical CSS props).

**State taxonomy (spec §26):**

| Kind | Tool | Examples |
|------|------|----------|
| UI state | Zustand | selected item, open dialogs, view mode, sidebar, theme |
| Remote/domain state | TanStack Query | library pages, media detail, dashboard widgets |
| Local state | useState | form fields, local toggles |
| Persistent preferences | tauri-plugin-store (JSON) + a settings store | theme, language, defaults, provider prefs |

**Component architecture:** feature folders `features/<feature>/` with `components/`,
`hooks/`, `api.ts` (typed command wrappers), `types.ts`. Shared UI in `components/ui/` from the
design system. Pages compose features.

## 4. Provider architecture (capability-based)

```
Provider interface (Rust trait + TS mirror types) — `domain/provider/trait_.rs`:
  search(query, content_type?) → Candidate[]
  get_details(id)   → MediaMeta
  get_nodes(id)     → NodeTree   (episodes/chapters/volumes)
  get_related(id)   → Relation[]
  get_external_ids(id) → ExternalId[]

ProviderCapabilities (all default off; an adapter declares what it implements):
  { search, details, nodes, related, images, auth: 'none'|'key'|'oauth' }
```

Reserved-but-unused flags: `reviews` and `seasonal` still exist on `ProviderCapabilities` but no
adapter sets them and no surface consumes them — they are placeholders for a possible reviews feed
and seasonal charts, not a shipped feature (MISSION-147). Enrichment is an *application* concern
(`EnrichService` re-fetches `get_details` and diffs provider-owned fields), not a trait method.

- Each provider declares capabilities; the app and the UI adapt (a "search only" provider never
  claims to enrich nodes) — spec §44.
- `ProviderCoordinator` handles: routing search queries to all enabled providers for the target
  contentType, rate-limit scheduling, exponential backoff + jitter on 429/5xx, timeouts,
  cancellation tokens, and error mapping into domain errors. The `search_all` fan-out enforces an
  overall deadline (`SEARCH_DEADLINE`, 6 s): a straggler is aborted and reported as timed out while
  the answering providers' hits still return, so one slow/unreachable provider never holds the
  Discover page in a loading state (MISSION-183).
- **Normalization layer:** each adapter maps provider JSON → unified `MediaMeta`/`NodeTree`.
  Domain never sees provider shapes (spec §6). New provider = new adapter crate module, no
  redesign.
- Provider fixtures/recorded responses enable offline tests (`TESTING.md`).

### Provider matrix (verified September 2026 — full detail in `API_PROVIDERS.md`)

This is the **shipped** adapter set in `infrastructure/providers/` (13 adapters). Providers that
appear in older design notes but were never built (TVDB, Trakt, BookBrainz, SIMKL, Annict, ISBNDB)
are listed as research only — see `API_PROVIDERS.md §16`; none has a mission.

| Provider | id | Content | Auth | Free? | Notes |
|----------|----|---------|------|-------|-------|
| AniList (GraphQL) | `anilist` | anime, manga, manhwa, manhua, novel | none (public) / Bearer token | yes | ~90 req/min; external ids incl. MAL/TMDB/AniDB/IMDb; optional OAuth sign-in (MISSION-130) |
| Jikan (REST v4) | `jikan` | anime, movie | none | yes | 3 rps / 60 rpm; mirrors MAL; anime/manga fallback |
| MangaDex | `mangadex` | manga, manhwa, manhua, novel | none (public) | yes | ~5 rps; chapters, covers, tags; must credit |
| Bangumi | `bangumi` | anime, manga, novel, web_novel, book | none | yes | CN ACGN; ~1 rps; cross-ids |
| WTR-LAB | `wtrlab` | web_novel | none | yes | CN/KR→EN translated web novels; ~2 rps; `__NEXT_DATA__` scrape (MISSION-131) |
| NovelUpdates | `novelupdates` | novel, web_novel | none (HTML scrape via webview bridge) | yes | LNReader-plugin selectors; ~1 rps; search/details/chapter-tree only (MISSION-065/129) |
| TMDB | `tmdb` | movie, tv | free API key | yes (non-commercial) | ~40 req/10s; attribution required |
| OpenLibrary | `openlibrary` | book | none | yes | 1 rps (3 rps with UA+email); works/editions/covers |
| Google Books | `googlebooks` | book | free key (optional) | yes | ~100 req/min/user default |
| Hardcover | `hardcover` | book, novel, web_novel | bearer token (public reads now require one) | yes | GraphQL (Hasura); indie |
| iTunes Search | `itunes` | podcast, music | none | yes | keyless; ~3 rps self-throttled; search-only (no details/nodes) |
| RAWG | `rawg` | game | free API key (optional) | yes | ~1 rps self-throttled; games database |
| GCD (Grand Comics DB) | `gcd` | comic | none | yes | ~2 rps self-throttled; comics/issues |


## 5. Search architecture

- **Local:** Rust `SearchService` builds parameterized FTS5 queries (§4 `DATABASE.md`), returns
  ranked results with match snippets. Debounced from the UI (TS).
- **External:** `ProviderCoordinator.searchAll()` runs providers in parallel (bounded), results
  normalized, passed through `IdentityService` to tag results as *"already in library"* /
  *"duplicate candidate"* before display. Combined result model: `{ local: [], external: [] }`.
  The fan-out is bounded by an overall deadline (6 s): results from providers that answered are
  returned immediately and providers that did not answer appear in `failures` as timed out
  (`MISSION-183`).
- Adding an external result → **Import flow**, never a raw insert (dedup, §3 `DOMAIN_MODEL.md`).

## 6. Import / Export pipelines

```
Import:  source(file | provider | manual | backup)
         → Parser → Validator → Normalizer(→ domain model)
         → Deduplicator(identity) → Preview(diff, conflicts)
         → Import transaction(+savepoints) → Result report
```

- Bulk import always shows a **preview** with per-item outcomes (new / duplicate / skipped /
  merge-conflict) and lets the user confirm or cancel (REQ-IMPORT-003).
- Runs as a background task with progress + cancellation; failures are contained per item
  (savepoint rollback) and reported, never aborting the batch silently.
- **Export:** JSON / CSV / Markdown (human-readable) via ExportService; SQLite backup is the
  BackupService path. Export streams to a user-chosen path (dialog) without blocking the UI.

### File import (MISSION-067 → 069)

The pipeline core (`domain::import`, `application::import_pipeline`) is format-agnostic; parsers
(`infrastructure::parsers`) implement the `ImportParser` trait and plug in unchanged.

**MyLore JSON format** (`JsonParser`): a top-level array of item objects. Every field is optional;
counts and years accept numbers **or** strings. Structural problems (not an array, a non-object
element) abort the file with a parse error; content problems are per-row validation issues.

```json
[
  {
    "title": "Sword of the Dawn",
    "title_original": "夜明けの剣",
    "alt_titles": ["Dawn's Sword"],
    "content_type": "novel",
    "format": "light_novel",
    "pub_status": "ongoing",
    "start_date": "2025-01-01",
    "end_date": null,
    "release_year": 2025,
    "language": "ja",
    "country": "JP",
    "content_rating": null,
    "pages": 320,
    "duration_min": null,
    "ep_count": null,
    "ch_count": null,
    "synopsis": "…",
    "people": [{ "role": "author", "name": "Test Author" }],
    "genres": ["Fantasy"],
    "tags": ["isekai"],
    "external_ids": [{ "provider": "anilist", "value": "42", "url": null }],
    "cover_url": "https://…",
    "banner_url": null,
    "my_status": "in_progress",
    "my_rating": 8,
    "my_review": "Lovely.",
    "progress": 12,
    "started_at": "2026-01-05",
    "completed_at": null,
    "repeat_count": 0
  }
]
```

`JsonParser` also reads the MISSION-072 user-state keys (`my_status`, `my_rating`, `my_review`,
`progress`, `started_at`, `completed_at`, `repeat_count`), so an export round-trips the user's list
state as well as the metadata.

**CSV import** (`CsvParser`) reads the file with a user-built `CsvMapping` (the MISSION-068 mapping
UI): each field names a CSV column; fields without a column stay `None` (the validator/normalizer
decide how to degrade the row). `default_content_type` applies one type to every row when the file
has no type column. `delimiter` is the CSV field delimiter, `separator` splits multi-value cells
(`alt_titles`, `genres`, `tags`, `external_id`). External-id cells must be `provider:value`
(e.g. `anilist:42`). Files are parsed `flexible`, so a ragged trailing line never aborts the batch.

- IPC: `import_file_preview` (parse + dedup → preview), `import_commit` (one transaction, savepoint
  per row; `plan` selects rows, null = every `New` row), `import_csv_headers` (column list for the
  mapping pickers), `import_file_detect` (MISSION-072: sniff `json`/`csv`/`anilist`/`goodreads`/
  `storygraph`). The webview picks the file (`<input type="file">` + `FileReader`) and passes the
  text — no fs/dialog plugin needed.
- `application::import_file_service` (`ImportFileService`) routes the five kinds to the right parser,
  detects format from content (MyLore array vs AniList collection for JSON; Goodreads/StoryGraph
  header sniff vs a mapped CSV), and reuses `ImportPipeline` for preview + savepoint commit.
- **Profile exports (MISSION-072):** the **AniList user export** (`AniListParser`), the **Goodreads
  library CSV** (`GoodreadsParser`), and the **StoryGraph CSV** (`StorygraphParser`) read their
  files' built-in, well-known shapes with no mapping UI. Besides metadata they carry the user's list
  state into `ParsedItem`'s `my_*` fields, which `ImportPipeline::insert_row` persists as a
  `tracking` row (status, dates, progress, repeat — normalized in `domain::import`) and a `review`
  row (rating, review) inside the same transaction. Ratings are normalized to the app's 1–10 integer
  scale (AniList score ÷10; Goodreads/StoryGraph ×2); statuses map (AniList CURRENT→in_progress,
  Goodreads `currently-reading`→in_progress, StoryGraph `Did Not Finish`→dropped, …); `repeat_count`
  is imported as a lifetime counter without changing the status (a Completed title with rereads
  stays Completed; a missing status with a repeat count becomes Completed; Repeat implies ≥ 1).
  Identity: AniList/MAL ids, Goodreads
  ISBN13 → provider `isbn` + Book Id → `goodreads`. The dialog detects the kind after reading the
  file, shows a profile badge, and skips the mapping table. MAL-via-Jikan and Trakt user lists are
  deliberately out of scope: Jikan has no user-list endpoint and Trakt needs OAuth (API_PROVIDERS.md).
- **Preview + confirm (MISSION-069):** as soon as a file is picked (JSON) or its Title column is
  mapped (CSV), the dialog runs `import_file_preview` automatically and renders the per-item
  outcome list (REQ-IMPORT-003) — a TanStack-Virtual list of `PreviewItem`s with `new` /
  `in_library` / `duplicate` / `invalid` badges and the row's issues. Only `New` rows are
  selectable (default: all); the chosen rows become the `ImportPlan` (`{rows}`) sent to
  `import_commit` on confirm. Cancel closes without writing. The effective CSV mapping sent to
  preview/commit always carries the chosen `delimiter`/`separator`, so a delimiter change
  re-analyzes the file via the `preview(kind, source, mapping)` query key.
- **Background commit (MISSION-070):** confirm spawns the import on the `TaskManager` (ARCHITECTURE
  §8) — `import_commit` resolves with the queued `TaskSnapshot` and the dialog streams `task-changed`
  progress with a cancel button; the report (REQ-IMPORT-004) arrives in the task's typed `result`.
- **Export (MISSION-071/073):** the Settings page's `ExportSection` picks a format (JSON / CSV / Markdown)
  and a destination through the native save dialog (`tauri-plugin-dialog`), then `export_media`
  spawns a `TaskKind::ExportFile` task. `ExportService::stream_to_path` streams rows (title-ordered
  via `media::list_ids`), writing to `<final>.partial` and renaming into place on commit — the
  `PartialExport` guard drops the partial on cancel/error. JSON uses the MISSION-068 import field
  names so an export round-trips back through the importer; **since MISSION-073 the row carries the
  user's list state too** (`progress`, `started_at`, `completed_at` from tracking `finished_at`,
  `repeat_count`), so a JSON export re-imports with status/rating/progress/dates intact. CSV uses a
  fixed 38-column header with `|`-joined multi-values; Markdown renders per-title sections. The
  success `ExportReport {format, total, path}` lands in the task's `result`.
- **Integration tests (MISSION-073):** `tests/import_export.rs` exercises the real pipeline against
  file-backed migrated DBs (`db::init`) using fixtures under `tests/fixtures/import/` (which also
  serve as sample files for the Import dialog). `infrastructure::test_support` is `#[cfg(test)]`-gated,
  so the integration tests define their own small helpers.
- **Review & notes (MISSION-074):** the detail page's Review tab edits the same `review` row the import
  writes. `commands/review.rs` exposes `review_get`/`review_save`/`review_delete` backed by
  `ReviewService` — `save` validates the media exists and the domain invariants (1–10 rating, spoiler
  flag requires text), preserves `created_at`, stamps `updated_at`, treats an entirely empty review as
  a delete, and logs a `reviewed` activity row. `commands/media.rs` adds single-media personal-tag
  commands (`media_tags`/`media_add_tag`/`media_remove_tag`) that resolve-or-create `tag-{uuid}`
  rows in the personal scope only (domain tags never surface). Frontend: `ReviewTab` + hooks in
  `features/library/review.ts`, i18n `review.*` EN/AR.
- **Favorites flag (MISSION-075):** `MediaListItem` carries the `review.favorite` flag (the repo's
  `media::list`/search/dashboard queries already selected `COALESCE(r.favorite, 0)`), and the grid /
  list / compact views render the shared `FavoriteFlag` heart on favorited rows. The favorites filter
  shipped earlier with the filter panel (MISSION-041) — it maps to the SQL `r.favorite = 1` predicate.
- **Collections (MISSION-076):** manual collections live in the M6 `collection` /
  `collection_member` tables. `commands/collection.rs` exposes 8 commands
  (`collection_list`/`create`/`rename`/`delete`/`members`/`bulk_add`/`remove_member`/`reorder`) backed
  by `CollectionService` — the ordering column is `collection_member.position`, and membership reads
  join `collection_member × media × LEFT JOIN review` so the detail rows carry progress + the
  `favorite` flag. **`collection_reorder` validates the given media-id set equals the current members**
  (guards against drift) and rewrites positions 0..n preserving `added_at`. The frontend Collections
  page (`/collections`) is a card grid with create/rename/delete dialogs; the detail page
  (`/collections/:id`) reorders members with **native HTML5 drag-and-drop** (no DnD library — handlers
  never read `dataTransfer`, so jsdom tests drive them via `fireEvent`) plus accessible Up/Down
  buttons, with optimistic cache writes that roll back on error. Bulk add to a collection from the
  library action bar now routes through `collection_bulk_add` (the MISSION-045 `BulkService`
  collection path was retired).
- **Smart collections (MISSION-077):** a collection is *computed* instead of manual when
  `collection.is_smart = 1` — `collection.filter_def` holds a JSON `SmartFilter`
  (content_type/format/pub_status/genre/tag/year/favorite + sort/ascending, all nullable, mirroring
  `LibraryFilters` + `LibrarySort`). `CollectionService::create_smart`/`update_smart_filter`
  (smart-only) persist the filter; `members()` **routes server-side** — a smart collection re-runs
  `media_repo::list` (sort/ascending resolved exactly like `media_service`) and batches through
  `MediaService::to_list_items`, so the frontend uses the same members query key with no conditional
  hooks; `list()`/`view()` compute the smart `member_count` via `media_repo::count`. Manual membership
  ops (`add_members`/`remove_member`/`reorder`) reject smart collections. Frontend: `SmartFilterForm`
  is the query builder (facet selects fed by `media_facets`), the library toolbar's **"Save as
  collection"** snapshots the active filter + sort into `collection_create_smart`, the Collections
  page shows a Smart badge + create-smart dialog, and the detail page renders computed members
  read-only with an "Edit filter" dialog.
- **Bulk ops (MISSION-078):** the library action-bar actions (`tracking_bulk_set_status`,
  `media_bulk_add_tag`, `media_bulk_delete`, `collection_bulk_add`) accept an optional `BulkFilter`
  (the 7 library facets). When present, `resolve_targets` maps it through the same `media_repo::list`
  query and the operation runs against the **whole filtered selection** server-side (the client's
  `ids` are ignored), so "apply to all N matching" never ships a giant id array over IPC. Every
  operation resolves with a **per-item `BulkResult`** (`total`/`succeeded`/`failed` + `failures`
  `{media_id, reason}`) — a media that can't move to the target status, an unknown id, or a FK
  violation is recorded instead of aborting the batch; `media_bulk_delete` returns a `BulkDeleteResult`
  whose `trash_ids` cover exactly the successful deletions so group undo is precise. The action bar
  surfaces this with a **scope toggle** ("Selected N" / "All N matching") and summary toasts.
- **Review metadata (MISSION-079):** StoryGraph-style mood / pace / content-warning fields live on the
  `review` row (`migration 0009` — `moods`/`content_warnings` as canonical JSON arrays, `pace` as a
  CHECK-constrained single value, `warnings_acknowledged_at`). The domain owns the fixed
  vocabularies (`Mood`/`Pace`/`ContentWarning` in `domain/review.rs`); `ReviewService::save`
  normalizes keys (vocabulary-validated, sorted, deduped) and treats the acknowledgment as metadata
  of the *current* warning set — **preserved when the set is unchanged, cleared when it changes or
  becomes empty**, never forced. `review_acknowledge_warnings` stamps `warnings_acknowledged_at` now
  (idempotent, requires a review with warnings). The detail-page hero renders the badges from the
  review row (reusing the shared `review.forMedia` cache) with a one-tap acknowledge; the Review tab
  edits them via chips. The `pace` column's CHECK stays server-side only (the vocabulary validation
  is duplicated in `features/library/reviewMeta.ts` for the pickers).
- **Stats (MISSION-080):** `StatsService::summary` wires the MISSION-027 pure `compute_stats`
  (`domain/stats.rs`) to the DB: `tracking_repo::tracked_media` (tracking JOIN media LEFT JOIN review —
  one row per tracked title carrying status, content type, rating, favorite, release year) plus
  `tracking_repo::progress_stats` (batched aggregates over countable node kinds; book chapters are
  weighed by page count and consumed episode minutes are summed into `consumed_hours`). Node-level
  durations win when present; when a movie/series has no per-node durations, `tracked_media` also
  carries the media's `duration_min`/`ep_count`/`current_position` and the service falls back to
  media-level watch time (film runtime, episode length × consumed episodes/position), so completed
  films and series count instead of reading 0 (MISSION-183). Stats are
  **real-data-only** — no `with_estimate` node-tree totals enter the picture. The `StatsView` DTO
  ships counts + distributions (keys are the enum strings reused for `coreStatus.*` / `contentType.*`
  i18n) over `stats_summary`; the Stats page renders seven tabular-numbers cards and four
  hand-rolled horizontal-bar charts (no chart library, logical properties keep it RTL-safe).
- **Recap (MISSION-082):** `RecapService::year` turns a year of activity (MISSION-051) into a
  celebratory recap. It reuses `calendar::activity_in_range` for the raw events (same projection),
  filters them to the *local* year (each RFC3339 timestamp converted via `chrono::Local`, queried
  with the same ±1-day window), and derives `RecapTotals` (distinct media per kind + progress-event
  count), `by_month` completions, `best_month`, `top_media` (top 5 by event count) and
  `longest_streak` (longest run of consecutive active days, counting the days of reading-log sittings)
  in one pass. `recap_repo::completed_genres`
  ranks the finished media's genres by distinct-media count. `YearRecap` ships over `recap_year`; the
  Recap page renders stat cards, highlights, a hand-rolled 12-bar month chart (`Intl` month names,
  best month in accent) and the standouts list.
- **Calendar (MISSION-081):** `CalendarService::month` assembles one month of **air dates** and
  **activity** per local calendar day. Air events come from `content_node.release_date` (direct
  `[start, next_month)` window) LEFT JOINed with media for title/content_type; activity events are
  bucketed by converting each RFC3339 `created_at` to `chrono::Local` and querying a **±1-day
  window**, so any event whose *local* date falls in the month is captured regardless of UTC offset.
  `calendar_repo::air_dates` / `activity_in_range` return `AirDateRow`/`ActivityRow` (title already
  joined); the service shapes `CalendarItem` (label via the shared `unit_label` — "E5"/"Ch7") and
  `CalendarDay` (no `today` — the frontend computes its own local today). `CalendarPage` renders a
  Sunday-start 7-column grid with `aria-pressed` day cells (accent dot = air, tertiary dot =
  activity), RTL-aware chevrons, and a day-list panel whose chips link to `library/:id`.
- **Reading recap (MISSION-083):** `ReadingRecapService::recap(year)` adds StoryGraph-style reading
  stats under the Stats page. `reading_repo::monthly_reading` scans consumed nodes in a ±1-day
  local-year window (state read/watched, content types book/novel/web_novel/manga/manhwa/manhua/comic);
  book chapters weigh by `page_count` (1 when unknown), non-book chapters count as chapters but
  0 pages — identical to MISSION-080's `consumed_pages`. Distinct finished media reuse
  `activity_in_range` (kind completed + reading type + local year). All-time taste distributions:
  moods/pace folded from the review rows' JSON metadata (`taste_rows`), formats from tracked
  reading media (`reading_formats`). Migration `0012` is index-only (`node_progress(read_at)`).
  `ReadingRecap` ships over `reading_recap`; the Stats page renders the **ReadingSection** (year
  select, three tabular cards, two hand-rolled month-bar charts and three horizontal distribution
  charts reusing the shared `DistributionChart`, extracted from StatsPage for reuse).
- **Reading log (optional source):** `ReadingLogService::sync` takes progress and reading time from an
  e-reader that writes one JSON file per book. Nothing runs until the user picks the folder in
  Settings, and no other feature depends on it. The file (`format: "mylore-reading-log"`,
  `version: 1`) holds `id`, `title`, `chaptersRead`, `status` (reading/later/finished/stopped) and
  optionally `author`, `workKind`, `workStatus`, `sourceUrl`, `genres`, `chapterCount`, `cover`
  (base64) and `sessions` (`startedAt`, `seconds`, `chars`); NovelReader writes it, and any other
  reader may. The library stays the user's: progress never moves back, a status chosen here gives way
  only when the reader's own status changes, a completed title is reopened by new chapters alone, and
  a title deleted here is not added again. Everything a sync writes is dated by the sittings, and a
  title without chapter rows has its chapters spread over them in the reading recap.
- **Reading groups (MISSION-114–118, planned seam):** decentralized friend groups for tracking
  novels/books together — local-first, no central server. Design constraints fixed up front:
  group data lives in its own tables (`reading_group` / `group_member` / `group_shelf` /
  `group_note`), never in the personal aggregates ADR-007 protects; cross-device references use a
  stable *work identity* (provider id or normalized title+author+year hash via the existing
  identity_candidates logic), since each device's `media` UUIDs differ. Conflict policy by
  ownership: CRDT (`yrs`) only for shared notes; each member's shelf is single-writer; group
  settings owner-only with an epoch. Transport is async store-and-forward over Nostr relays behind
  a `p2p` cargo feature (default build stays dependency-free), outbox-first so nothing is lost
  offline.
  - **Shipped (MISSION-114):** the **local model** — migration `0014_reading_groups.sql` adds the
    four tables (a `group_shelf` table is included beyond the original parenthetical list because
    per-member shelves are core to MISSION-108/117); `domain/reading_group.rs` holds the pure
    entities + `work_key`; `ReadingGroupService` provides group/member/shelf/note CRUD, the local
    opt-in prefs (`readingGroup.*` in `settings`, opt-in **off** by default, member id minted on
    first read), and the manual **`group_state.json`** export/import (merge by primary key,
    last-write-wins on `updated_at`, idempotent) as the first transport. `epoch` bumps on member
    removal as the seam MISSION-118's key rotation consumes. Still pending: 117 (UI + spoiler
    gates + opt-in privacy screen), 118 (hardening).
  - **Shipped (MISSION-115):** the **CRDT + E2EE engine**, behind a default-off `p2p` cargo
    feature (`--features p2p`; `yrs` + `chacha20poly1305` + `getrandom`). `application/`
    `reading_group_p2p.rs` owns: the group key (XChaCha20-Poly1305, minted on first use, stored in
    the shared secret store under `readingGroup.key.<group_id>`), envelope sealing with
    `group_id|epoch` as AAD (so a removed-member epoch bump invalidates old envelopes), the
    out-of-band **invite** (`mylore://group-invite#…` link + QR JSON carrying group id, key, epoch
    and relays; accept creates the local replica, imports the key, saves the relays and adopts the
    invite's epoch — required after a key rotation), and the **notes document** — a
    `yrs` map of note id → body with a state-vector handshake so only missing updates travel
    (`reading_group_note_sync` returns the peer's diff, encrypted), plus a size/time compaction
    policy (`pending_ops`/`compacted_at` on `group_doc`). A build without the feature exposes the
    same IPC surface and returns a clear "compiled without p2p" error. Transport (116) drives
    these primitives over relays; the UI (117) surfaces them.
  - **What E2EE covers:** envelopes leaving the device are encrypted; the locally stored document
    is plaintext like the rest of the DB (at-rest protection is SQLCipher, MISSION-112).
  - **Shipped (MISSION-116):** the **relay transport**, on the *same* `p2p` feature (`nostr-sdk`
    with rustls/webpki roots — no OpenSSL). `application/reading_group_transport.rs` defines a
    narrow `GroupTransport` trait (`publish`/`fetch` of already-sealed envelopes) with two
    implementations: a real **Nostr** client (kind `21337` events tagged with the group only,
    content = base64 chunk; relays added per group) and an **in-memory relay** for
    tests. **Outbox-first:** `reading_group_note_edit` queues the sealed envelope in
    `group_outbox` *before* any relay is contacted, and a sync pass flushes it (a failure leaves
    the row pending for the next attempt), so an offline window never loses a change. **Dedup:**
    a delivered envelope is claimed once by message id (`group_event_seen`), so re-pulling the
    same events cannot disturb the document. **Chunking:** envelopes over ~60KB are split into
    `MLC1`-headed chunks (message id + seq + total) and reassembled on arrival; an incomplete
    group is withheld until the next pass. Sync runs as `TaskKind::GroupSync` on the existing
    TaskManager, so `task_changed` streams progress. Relays are group settings — **owner-only** —
    trimmed, deduped and capped at 8. IPC: `reading_group_relays_get/set`, `reading_group_sync_now`.
  - **Shipped (MISSION-117):** the **UI**, behind an explicit opt-in. `/groups` is the gate until
    the user turns the feature on: the privacy screen names what leaves sealed, what a relay can
    still see, and what never leaves. `/groups/:id` is an **alignment matrix —
    works × members** — because the point of a group is where everyone is in the *same* work; a
    member's cell shows their recorded status and progress. **Spoiler gating:** a note is hidden
    while its author's recorded progress is ahead of the reader's, so the gate is real data and
    lifts by itself; a hidden note's body is not rendered at all (a blur would still be readable),
    and revealing is per note. The thread reads the **synced document** in a `p2p` build and the
    `group_note` table otherwise, with the same gate, so what you read is what a sync moves (note
    ids are `n:{ms}:{author}:{uuid}` — the document stores only id → body). The page also carries
    E2EE/relay badges, `Sync now` with the live task and its typed report, member management, the
    owner-only relay set, and the `group_state.json` export/import that makes 114's manual
    transport reachable. `reading_group_work_key` exposes the domain's key derivation so the UI
    cannot drift from it.
  - **Hardening (MISSION-118):** three things the earlier missions left open.
    **(a) The relay learns nothing about the work.** The `t` tag is gone: an envelope's plaintext is
    framed `MLG1 || topic || NUL || yrs-update` and sealed whole, so the work key travels *inside*
    the ciphertext. An event carries the group id and base64 chunks — nothing else. The topic is
    resolved after decryption (`topic_of`) for the dedup key, and `note_sync` refuses an envelope
    whose topic is not the work it was asked for, so a payload cannot be replayed into another
    work's document.
    **(b) Forward secrecy.** `rotate_group_key` (owner-only) mints a fresh 32-byte key, bumps the
    group's epoch and drops the queued envelopes, which were sealed under the old key and are
    undeliverable once the others re-key. Removing a member rotates automatically. Because every
    accepted invite makes the joiner the owner of *its own* replica, the members who stay must
    accept a freshly created invite to keep reading — the UI says exactly that, in the removal
    dialog and in a toast.
    **(c) The roster and the shelves ride the sync channel.** A reserved topic (`~state`, never a
    valid work key) holds conflict-free maps: `members` (id → display name), `shelf`
    (`id NUL work_key` → entry) and the owner-written `revoked` set (id → `""`, MISSION-181). Each
    sync announces *this* device's own rows — single-writer per
    member, so nothing conflicts — and a received state envelope is projected into
    `group_member`/`group_shelf` (`project_state`), which is what fills the alignment matrix from
    the wire instead of by hand. The projection only adds or refreshes announced members — with
    one exception, **revocations** (MISSION-181): a removal records `group_member.removed_at` as a
    local tombstone *and* the owner's next state announcement writes the member id into a
    document-owned `revoked` map; `project_state` drops revoked ids (and their shelf rows) and
    refuses to project their announcements again, so a removed member cannot return from a stale
    state document. A deliberate re-add by the owner lifts the tombstone and clears the map entry.
    Cryptographic enforcement stays the key rotation, not the document.
  - **Shipped (MISSION-162): relay resilience.** The transport no longer treats a relay set as one
    publish target. `connect` registers the set with `and_connect` and returns the URLs the pool
    accepted (a rejected URL is logged, not swallowed); `publish` reads `nostr-sdk`'s per-relay
    `Output` — **one relay taking the event means sent, an empty success set means the row stays
    queued** (it used to mark a fully-failed send as sent). A pass in which every relay fails comes
    back as a normal report with `published = 0` and the envelopes still pending, and a failed
    `fetch` is skipped rather than raised, so a total outage degrades instead of failing the task
    — the GroupSync task ends with "Queued — no relay reachable". `GroupTransport::relay_status`
    exposes each relay's reachability (`RelayStatus { url, reachable, detail }`), the real one via
    a **bounded** connect probe (3 s) so a page cannot hang; `GroupRelayView.status` carries it to
    the UI, which shows a dot and label per relay and the queued line where the relays are set.
    No migration: the outbox already held every envelope, only the reporting was wrong.
  - **Threat model (explicit):** E2EE (XChaCha20-Poly1305, group key in the OS keyring, shared
    only via out-of-band QR/link invite) protects payloads, but public relays still observe
    metadata — IP address, pubkey, timing, packet sizes, group size. The feature is therefore
    fully opt-in behind an explicit privacy screen stating what leaves the device, ships relay +
    E2EE status badges, supports self-hosted relays, avoids presence indicators entirely, and
    rotates the group key (new epoch) when a member is removed.

## 7. Backup & Restore

`BackupService` in Rust: snapshot (VACUUM INTO) + assets manifest + meta.json → `.mylore` zip.
Restore validates, quarantines current data, swaps, verifies. Automatic scheduling + rotation.

**Shipped (MISSION-084/085):** `BackupService::create` packs a consistent `VACUUM INTO` snapshot of
the live WAL database, every cached asset file, and a `meta.json` manifest (format version,
counts, asset id → archive-path map) into `{data_dir}/backups/mylore-<stamp>-<id>.mylore` — a
plain deflate zip. Writes go to a `.partial` sibling renamed into place on success; a drop guard
removes the partial and the temp snapshot on failure or cancellation. Every archive is
re-opened and validated before success is reported: manifest parses at the current format
version, the embedded snapshot passes `PRAGMA integrity_check`, and its media count matches the
manifest. `backup_create` runs as a cancelable `TaskKind::Backup` task on the TaskManager
(`BackupReport` as the typed result); `backup_validate(path)` validates any archive on demand.

**Restore (MISSION-085):** `BackupService::restore(path)` validates with zero side effects,
stages the archive's contents, closes the live pool (the DB files are locked on Windows while
open), quarantines the current database + images under `{data_dir}/quarantine-…` (original
names, so rollback is a plain move back), swaps the restored data into place, repoints each
manifest asset's `local_path` at its restored file, and verifies the result — rolling back on
any failure. There is no cancellation checkpoint after validation (a dropped future mid-swap
would skip the rollback). The restore closes the managed pool, so it reports
`restart_required: true` and the UI restarts the app (`TaskKind::Restore`, not cancelable by
design). Scheduling + rotation (086) and the UI (088) build on this format.

**Schedule + rotation (MISSION-086):** backup preferences (`BackupPrefs` — auto on/off,
interval hours, keep count) live in the `settings` table under `backup.*` keys with safe
defaults (off / 24h / 10). Every `create()` applies the retention policy afterwards:
`rotate(keep)` keeps the newest N archives plus the newest of each older month ("N + monthly"),
sorting by the stamp embedded in the file name and never touching foreign files. At startup the
app checks ~20s in whether an automatic backup is due (enabled + newest archive older than the
interval) and creates one directly — logged, not routed through the task list. Before pending
migrations are applied at startup (MISSION-087), `pre_migration_backup` snapshots the old
database through its own short-lived pool — best effort: a failed backup logs a warning and
startup continues, since sqlx already wraps each migration in its own transaction.

**Backups UI + recovery (MISSION-088):** the Settings page gains a Backups section (preferences
saved on change, "back up now" as a followed task, archive list with per-archive validate /
restore / delete — deletes are re-derived server-side so only real archives in the backups
folder can go). Startup connects first and checks integrity separately: on corruption the app
launches in **recovery mode** (`AppHealth` flag) instead of dying in setup; a route-level
HealthGate swaps the shell for the RecoveryScreen only when `database_ok === false`, offering
restore-from-list / restore-via-file-dialog / two-step start-fresh. Every recovery action
closes the pool to unlock files and ends with an explicit restart note.

**Merge (MISSION-089):** `MergeService` wires MISSION-028's merge policy to the database at the
repository-`MediaRecord` level (survivor-preferred scalars, unioned sets, duplicate main title →
alternative, provider-unique external ids). `merge_plan` previews field conflicts and what will
move; `merge_apply` snapshots the duplicate into trash as a rich undo image (kind `merge`: full
record + node ids + moved flags + collection ids) before folding metadata, re-keying
nodes/review/tracking/collections onto the survivor and deleting it. Restoring that trash entry
reverses the whole merge — nodes pull back, a borrowed review/tracking goes home, memberships
re-add additively. The UI entry is the bulk bar's Merge action on exactly two selected titles:
pick survivor → conflict preview → apply.
(Full design: `DATABASE.md §7`.)

**Shortcuts & palette (MISSION-090):** the complete keyboard map lives in one shared source
(`shortcuts/map.ts`: Mod+K palette, Mod+Enter quick capture, Mod+N add title, ? help) rendered
by the shell's ShortcutsDialog so help and bindings can't drift. The shell mounts global
overlays — palette, quick capture, GlobalAddMedia (controlled-mode AddMediaDialog opened by
Mod+N or the palette's window-event protocol) — each mounted only while open so provider-less
shells keep rendering.

## 8. Background tasks

- **E2E (MISSION-097):** Playwright drives the real renderer over the Vite dev server in the
  installed Edge channel; the Tauri IPC boundary is stubbed pre-boot
  (`window.__TAURI_INTERNALS__` shim with per-command fixtures, invocation recording, and faked
  event/store/dialog plugins). Five user flows — add, search, track, import, backup/restore —
  run deterministically and offline. The suite doubles as a UI-defect detector: its first run
  surfaced the undefined-task-id cache collision, a latched "Backing up…" button and
  unscrollable dialogs, all fixed.
- **Release pipeline (MISSION-099/100):** versions are single-sourced by
  `scripts/release.mjs` (package.json / tauri.conf.json / Cargo.toml; `check` is a CI gate).
  Tagging `v*` runs `.github/workflows/release.yml`: a three-platform matrix builds installers
  via tauri-action into a draft GitHub Release (prerelease on pre-release tags); Windows/macOS
  signing steps activate only when their secrets are provisioned. Release stages and their
  gates live in `MILESTONE-REPORT.md` (Alpha reached at 0.1.0-alpha.1).

Unified `TaskManager` (**implemented**): every long operation (import, export, metadata sync, image
download, backup, migration, provider search) is a cancelable task with states
`queued → running(p) → success|failed|cancelled`, progress events to the UI, and a typed result.
`TaskManager` is managed as `Arc<TaskManager>`; its emitter forwards every change as a `task-changed`
event (payload `TaskSnapshot`). The import confirm command spawns a `TaskKind::ImportFile` task that
runs `ImportPipeline::commit_with_progress` inside `tokio::select!` against a cooperative cancel
flag; the export command spawns a `TaskKind::ExportFile` task that streams rows the same way.
Cancellation propagates to Tokio tasks and HTTP requests (drop-based cancellation).
**Progress is coalesced and now fine-grained (MISSION-156):** `TaskReporter::progress` drops a tick
whose percent equals the last emitted one, so an import/export ticking once per row emits ~100
events instead of one per row; `BackupService::create_with_progress`, `restore_with_progress` and
`sync_now_with_progress` tick per cached file / staged asset / flushed envelope, and the commands
map those into the 5–95 band (resolving at 100).

- `domain::task::TaskSnapshot` — id, kind, title, state, `progress: Option<u32>`, message, error,
  `result: Option<Value>` (the typed outcome, e.g. the `ImportReport` on a successful import).
- `application::task_service::{TaskManager, TaskReporter}` — spawn/get/list/cancel; the reporter's
  watch channel backs `cancel` and progress.
- `commands::tasks::{task_list, task_get, task_cancel}` (+ the `task-changed` event via codegen).
- Frontend: `useImportTask(taskId)` subscribes to `task-changed` per task, falls back to `task_get`,
  and invalidates library queries on success; `useTaskCancel` requests cancellation. `ImportFileDialog`
  streams progress with a cancel button and shows the report from the task's `result`.

## 9. Error handling

- **Provider offline testing (MISSION-098):** recorded fixtures for all ten providers live under
  `tests/fixtures/<provider>/` and every adapter test serves them through in-process wiremock
  servers with injected base URLs — the provider suite never touches the real network. A shared
  harness (`test_support::fixture` + `mount_get`/`mount_post`) replaces per-provider readers,
  and a fixture-integrity test validates the whole corpus (non-empty, JSON parses).

- **Domain errors** (`MediaNotFound`, `InvalidStatus`, `DuplicateConflict`) — typed enums in Rust.
- **Infrastructure errors** (`DbError`, `IoError`, `BackupCorrupt`).
- **Provider errors** (`RateLimited{retryAfter}`, `Timeout`, `ProviderDown`, `NotFound`,
  `AuthFailed`, `NormalizationError`).
- Commands return `Result<T, AppError>`; the TS wrapper maps `AppError` to typed JS errors with
  user-facing messages + codes. No empty `catch {}` anywhere (spec §42).
- UI error surfaces: inline field errors, toast for transient, dedicated retry/empty states.
- **States audit (MISSION-091):** every data surface implements the full set — loading skeleton
  (`role="status"`), calm empty state, error with retry — verified across all 18 surfaces and
  pinned by tests (search retry-recovery, collection-detail error, calendar skeleton,
  backups-empty). New data surfaces must ship all four states plus their tests.

## 10. Logging

- Rust `tracing` → rolling files under app-data `logs/`, max size + rotation, no secrets
  (API keys redacted by type — provider settings never logged).
- Levels: error/warn by default; `debug` toggle in settings; stdout mirror in dev.
- Frontend console errors forwarded to the same file in dev; release keeps a minimal logger.

## 11. Security

- **Capabilities (least privilege):** custom commands only; do **not** expose
  `fs:allow-*`/`shell:allow-*`/`http:allow-*` globals to the webview. Dialog plugin scoped to
  pick paths; HTTP happens in Rust. CSP in `tauri.conf.json`; no remote origins; no devtools in
  release.
- **API keys:** stored via OS keyring (`keyring` crate), encrypted fallback file with a
  per-machine key; never in git, never in logs (spec §46).
- IPC commands validate/parse all inputs; SQL via bind params only.
- Shell: only an explicitly scoped "open external link" action via `shell` open API for
  provider URLs, with allowlist of schemes.

## 12. Performance

- Startup: minimal bootstrap → render shell → lazy-load data queries (spec §100).
- Virtual lists (10k+), windowed queries, debounced search, image cache on disk + memoized
  components; indexes per `DATABASE.md §5`.
- Benchmarks in CI: search latency, insert, bulk import, startup, memory (spec §99).
- No premature optimization; measure before and after.
- **Implemented state (MISSION-094):** library + import preview are virtualized; covers batch-
  resolve through the disk cache; type-ahead search is debounced (200ms) with previous results
  kept on screen; setup logs database-phase durations for startup regressions.

## 13. i18n & RTL

- **Density tiers (MISSION-095):** a `UiDensity` preference reflected as `data-density` on the
  root; compact mode overrides the `--control-height*` tokens so every consuming control
  tightens globally. Micro-interactions stay restrained by design: uniform
  `duration-150 ease-out` transitions clamped under `prefers-reduced-motion`.

- `i18next` + ICU; locales `en`, `ar`, `tr` and `es` (MISSION-163), provider names/titles kept
  in original script. A single `LOCALES` descriptor table (`src/i18n/locales.ts`) is the source
  for the switcher list, its compact labels and each language's writing direction, so adding a
  language is one row and `en`/`ar` keep their trees there while `tr`/`es` live in sibling
  modules; `locales.test.ts` enforces key parity across every language.
- Layout via **logical CSS properties** and Tailwind `rtl:` variants - mirrored navigation,
  sidebars, and text alignment work without separate stylesheets.
- Directional icons flip with `rtl:rotate-180`; horizontal keyboard navigation (tabs, tree
  expand/collapse) inverts under RTL; media titles carry `dir="auto"` for mixed-direction
  content (MISSION-092 pass).
- Design tokens and components tested in both directions and with long CJK/Arabic titles
  (REQ-UX-003, NFR-I18N).

## 14. Accessibility

- WCAG AA verified (MISSION-093): a contrast regression test parses the design tokens and
  asserts every text tier ≥ 4.5:1 on both backgrounds in both themes; `--text-tertiary` was
  retuned to meet it. Focus ring, skip link, reduced-motion clamping, dialog labels and
  aria-current navigation are pinned by the shell a11y suite.

Keyboard-first, focus management per route, ARIA via Radix, WCAG 2.1 AA contrast in both themes,
`prefers-reduced-motion` support, screen-reader labels on all icons/actions (REQ-UX-004).
