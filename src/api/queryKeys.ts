/* MISSION-035 — Typed query-key factory. Keys are readonly tuples built in
   exactly one place so cache entries can only collide by intent, and scope
   invalidation with the `*s`/list/detail fan-out pattern. Domains mirror upcoming
   commands; consumers arrive with later missions. */

import type { CsvMapping } from "@/api";

export interface MediaListFilters {
  content_type?: string | null;
  format?: string | null;
  pub_status?: string | null;
  genre?: string | null;
  tag?: string | null;
  year?: number | null;
  favorite?: boolean | null;
  search?: string | null;
  sort?: string | null;
  ascending?: boolean | null;
  limit?: number | null;
  offset?: number | null;
}

export const queryKeys = {
  media: {
    all: () => ["media"] as const,
    lists: () => ["media", "list"] as const,
    list: (filters: MediaListFilters) => ["media", "list", filters] as const,
    /** Live library title count for the status bar (MISSION-146). Nested under
        `list` so the existing `lists()` invalidations refresh it for free. */
    count: () => ["media", "list", "count"] as const,
    facets: () => ["media", "facets"] as const,
    details: () => ["media", "detail"] as const,
    detail: (id: string) => ["media", "detail", id] as const,
    /** Provider-owned fields the user pinned by editing them (MISSION-161). */
    overrides: (id: string) => ["media", "overrides", id] as const,
    nodes: (id: string) => ["media", "nodes", id] as const,
    /** Personal tags linked to one media (MISSION-074). */
    tags: (id: string) => ["media", "tags", id] as const,
    /** Batch-resolved cover/banner assets (MISSION-062). `key` is the sorted,
        joined asset-id list so the same set dedupes to one cache entry. */
    assets: (key: string) => ["media", "assets", key] as const,
  },
  dashboard: {
    all: () => ["dashboard"] as const,
    summary: () => ["dashboard", "summary"] as const,
  },
  tracking: {
    all: () => ["tracking"] as const,
    detail: (mediaId: string) => ["tracking", "detail", mediaId] as const,
  },
  review: {
    all: () => ["review"] as const,
    forMedia: (mediaId: string) => ["review", "media", mediaId] as const,
    /** Aggregate Reviews hub listing (MISSION-144). */
    list: () => ["review", "list"] as const,
  },
  collection: {
    all: () => ["collection"] as const,
    lists: () => ["collection", "list"] as const,
    detail: (collectionId: string) => ["collection", "detail", collectionId] as const,
    /** A collection's members in display order (MISSION-076). */
    members: (collectionId: string) => ["collection", "members", collectionId] as const,
  },
  stats: {
    all: () => ["stats"] as const,
    /** Whole-library statistics overview (MISSION-080). */
    summary: () => ["stats", "summary"] as const,
  },
  calendar: {
    all: () => ["calendar"] as const,
    /** One month of air/release dates + activity (MISSION-081). */
    month: (year: number, month: number) => ["calendar", "month", year, month] as const,
  },
  recap: {
    all: () => ["recap"] as const,
    /** Year-in-review recap (MISSION-082). */
    year: (year: number) => ["recap", "year", year] as const,
  },
  readingRecap: {
    all: () => ["readingRecap"] as const,
    /** Reading recap for one year (MISSION-083). */
    year: (year: number) => ["readingRecap", "year", year] as const,
  },
  /** Sessions synced from the user's e-reader. */
  readingLog: {
    all: () => ["readingLog"] as const,
    history: (mediaId: string | null) => ["readingLog", "history", mediaId] as const,
  },
  search: {
    all: () => ["search"] as const,
    local: (query: string, contentType?: string) =>
      contentType
        ? (["search", "local", query, contentType] as const)
        : (["search", "local", query] as const),
    external: (query: string, content_type: string | null) =>
      ["search", "external", query, content_type] as const,
  },
  import: {
    all: () => ["import"] as const,
    csvHeaders: (source: string, delimiter: string) =>
      ["import", "csv", "headers", source, delimiter] as const,
    /** Sniffed file kind (MISSION-072): `json`/`csv`/`anilist`/`goodreads`/
        `storygraph`, keyed by source so re-picking a file re-detects. */
    detect: (source: string) => ["import", "detect", source] as const,
    /** Per-file import preview (MISSION-069): keyed by kind + source + the
        effective mapping so any mapping change re-analyzes the file. */
    preview: (kind: string, source: string, mapping: CsvMapping | null) =>
      ["import", "preview", kind, source, mapping] as const,
  },
  trash: {
    all: () => ["trash"] as const,
    lists: () => ["trash", "list"] as const,
    list: () => ["trash", "list"] as const,
  },
  settings: {
    all: () => ["settings"] as const,
    preferences: () => ["settings", "preferences"] as const,
    /** Provider settings rows (MISSION-063). */
    providers: () => ["settings", "providers"] as const,
    /** Backup preferences (MISSION-086). */
    backupPrefs: () => ["settings", "backupPrefs"] as const,
    /** Folder watched for e-reader logs, and what its last sync did. */
    readingLogFolder: () => ["settings", "readingLogFolder"] as const,
    readingLogReport: () => ["settings", "readingLogReport"] as const,
    /** At-rest encryption posture (MISSION-112). */
    dbSecurity: () => ["settings", "dbSecurity"] as const,
  },
  backups: {
    all: () => ["backups"] as const,
    /** Archive listing, newest first (MISSION-088). */
    list: () => ["backups", "list"] as const,
  },
  health: {
    all: () => ["health"] as const,
    /** Startup database health — gates the recovery screen (MISSION-088). */
    app: () => ["health", "app"] as const,
  },
  task: {
    all: () => ["task"] as const,
    detail: (taskId: string) => ["task", "detail", taskId] as const,
  },
  readingGroup: {
    all: () => ["readingGroup"] as const,
    /** Local opt-in flag + this device's member identity (MISSION-117). */
    prefs: () => ["readingGroup", "prefs"] as const,
    lists: () => ["readingGroup", "list"] as const,
    list: () => ["readingGroup", "list"] as const,
    detail: (groupId: string) => ["readingGroup", "detail", groupId] as const,
    /** One member's shelves, or the whole group's when `memberId` is null. */
    shelf: (groupId: string, memberId: string | null) =>
      ["readingGroup", "shelf", groupId, memberId] as const,
    /** A work's discussion thread (MISSION-117). */
    thread: (groupId: string, workKey: string) =>
      ["readingGroup", "thread", groupId, workKey] as const,
    /** Shared-key presence + fingerprint for the E2EE badge (MISSION-115). */
    keyStatus: (groupId: string) => ["readingGroup", "keyStatus", groupId] as const,
    /** Relay set + unsynced outbox depth (MISSION-116). */
    relays: (groupId: string) => ["readingGroup", "relays", groupId] as const,
  },
} as const;
