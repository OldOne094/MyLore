/* MISSION-038 — Library feature data layer. Maps the user-facing input shape
   to the flat IPC arg shape (empty optional fields become null) and exposes a
   typed mutation that invalidates every library list on success. */

import { keepPreviousData, useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { useMemo } from "react";
import { useTranslation } from "react-i18next";
import {
  assets_resolve,
  media_count,
  media_create,
  media_enrich,
  media_facets,
  media_get,
  media_list,
  media_nodes,
  media_overrides,
  media_set_banner,
  media_set_cover,
  media_update,
  node_progress_range,
  node_progress_set,
} from "@/api";
import { invalidateLibrary, queryKeys } from "@/api";
import { useToast } from "@/components/ui";
import type { ContentNode, ProgressSummary } from "@/api";
import { asList } from "@/lib/asList";
import { usesCounter, type CounterField } from "./mediaFields";
import type { AddMediaInput } from "./types";

export interface MediaCreateArgs {
  title: string;
  contentType: string;
  format: string | null;
  pubStatus: string | null;
  synopsis: string | null;
  releaseYear: number | null;
  language: string | null;
  country: string | null;
  pages: number | null;
  durationMin: number | null;
  epCount: number | null;
  chCount: number | null;
  genres: string[];
}

/** A slim row returned by `media_list`, backing the library grid. */
export interface MediaListItem {
  id: string;
  content_type: string;
  title: string;
  pub_status: string;
  release_year: number | null;
  cover_asset_id: string | null;
  updated_at: string;
  /** User's favorite flag (MISSION-075), rendered as a heart in the views. */
  favorite: boolean;
  /** Derived progress summary driving the in-grid quick controls (MISSION-049). */
  progress: ProgressSummary;
}

/** A selectable facet value (`genre`/`tag` rows carry an id + display name). */
export interface MediaFacetOption {
  id: string;
  name: string;
}

/** Full aggregate returned by `media_get`, backing the detail page (MISSION-042). */
export interface MediaDetail {
  id: string;
  content_type: string;
  format: string | null;
  title_main: string;
  title_original: string | null;
  synopsis: string | null;
  pub_status: string;
  start_date: string | null;
  end_date: string | null;
  release_year: number | null;
  language: string | null;
  country: string | null;
  content_rating: string | null;
  pages: number | null;
  duration_min: number | null;
  ep_count: number | null;
  ch_count: number | null;
  cover_asset_id: string | null;
  banner_asset_id: string | null;
  provider: string | null;
  provider_url: string | null;
  metadata_refreshed_at: string | null;
  created_at: string;
  updated_at: string;
  alt_titles: { lang: string; title: string }[];
  people: string[];
  genres: string[];
  tags: string[];
  external_ids: { provider: string; ext_id: string; url: string | null }[];
  relations: { to_id: string; relation: string }[];
}

/** Distinct filter values present in the library (MISSION-041). */
export interface MediaFacets {
  formats: string[];
  genres: MediaFacetOption[];
  tags: MediaFacetOption[];
  years: number[];
}

export interface MediaListArgs {
  contentType: string | null;
  format: string | null;
  pubStatus: string | null;
  genre: string | null;
  tag: string | null;
  year: number | null;
  favorite: boolean | null;
  search: string | null;
  sort: string | null;
  ascending: boolean | null;
  limit: number | null;
  offset: number | null;
}

/** Default library listing: everything, title ascending. */
export const MEDIA_LIST_DEFAULT_ARGS: MediaListArgs = {
  contentType: null,
  format: null,
  pubStatus: null,
  genre: null,
  tag: null,
  year: null,
  favorite: null,
  search: null,
  sort: "title",
  ascending: true,
  limit: null,
  offset: null,
};

export function toMediaCreateArgs(input: AddMediaInput): MediaCreateArgs {
  return {
    title: input.title,
    contentType: input.contentType,
    format: input.format ?? null,
    pubStatus: input.pubStatus ?? null,
    synopsis: input.synopsis ?? null,
    releaseYear: input.releaseYear ?? null,
    language: input.language ?? null,
    country: input.country ?? null,
    pages: counterArg(input, "pages", input.pages),
    durationMin: counterArg(input, "durationMin", input.durationMin),
    epCount: counterArg(input, "epCount", input.epCount),
    chCount: counterArg(input, "chCount", input.chCount),
    genres: input.genres,
  };
}

/** A counter reaches the command only when its content type uses it
    (MISSION-159), so what is stored never depends on which surface built the
    input — a novel cannot carry an episode count. */
function counterArg(
  input: AddMediaInput,
  field: CounterField,
  value: number | undefined,
): number | null {
  return usesCounter(input.contentType, field) ? (value ?? null) : null;
}

export function useAddMedia() {
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: (input: AddMediaInput) => media_create(toMediaCreateArgs(input)),
    onSuccess: async () => {
      await queryClient.invalidateQueries({ queryKey: queryKeys.media.lists() });
      await queryClient.invalidateQueries({ queryKey: queryKeys.dashboard.all() });
    },
  });
}

/** The hand-editable fields of a media (MISSION-161). */
export interface UpdateMediaArgs {
  id: string;
  title: string;
  pubStatus: string;
  format: string | null;
  synopsis: string | null;
  releaseYear: number | null;
  genres: string[];
  /** Field keys to release back to the provider, so a refresh may take them again. */
  unpin: string[];
}

/** Apply a hand edit to a media's metadata (MISSION-161). Genres feed the facet
    menu and the title feeds the dashboard, so both are invalidated with the
    detail row. */
export function useUpdateMedia() {
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: (input: UpdateMediaArgs): Promise<string> => media_update(input),
    onSuccess: async (_id, input) => {
      await Promise.all([
        queryClient.invalidateQueries({ queryKey: queryKeys.media.detail(input.id) }),
        queryClient.invalidateQueries({ queryKey: queryKeys.media.overrides(input.id) }),
        queryClient.invalidateQueries({ queryKey: queryKeys.media.lists() }),
        queryClient.invalidateQueries({ queryKey: queryKeys.media.facets() }),
        queryClient.invalidateQueries({ queryKey: queryKeys.dashboard.all() }),
      ]);
    },
  });
}

/** The provider-owned fields the user pinned by editing them (MISSION-161). */
export function useMediaOverridesQuery(id: string) {
  return useQuery({
    queryKey: queryKeys.media.overrides(id),
    queryFn: () => media_overrides({ id }),
    enabled: id.length > 0,
  });
}

/** Replace or clear a media's cover (MISSION-167). It goes through the image
    pipeline rather than writing a URL onto the row, so the image is downloaded
    once and cached for offline use. `null` removes the cover. */
export function useSetMediaArt(id: string, slot: "cover" | "banner") {
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: (url: string | null): Promise<unknown> =>
      slot === "cover" ? media_set_cover({ id, url }) : media_set_banner({ id, url }),
    onSuccess: async () => {
      await Promise.all([
        queryClient.invalidateQueries({ queryKey: queryKeys.media.detail(id) }),
        queryClient.invalidateQueries({ queryKey: queryKeys.media.lists() }),
      ]);
    },
  });
}

/** Read the library grid; keyed under the list fan-out so adds invalidate it. */
export function useMediaListQuery(args: MediaListArgs = MEDIA_LIST_DEFAULT_ARGS) {
  return useQuery({
    queryKey: queryKeys.media.list(args),
    queryFn: async () => asList(await media_list(args)),
    // A new filter keeps the old shelf up until its own result is in.
    placeholderData: keepPreviousData,
  });
}

/** Distinct filter values present in the library (MISSION-041). */
export function useMediaFacetsQuery() {
  return useQuery({
    queryKey: queryKeys.media.facets(),
    queryFn: async () => {
      // A facets reply is an object of lists; normalise each one so a
      // wrong-shaped payload cannot take the filter panel down (MISSION-157).
      const value = await media_facets();
      return {
        formats: asList(value?.formats),
        genres: asList(value?.genres),
        tags: asList(value?.tags),
        years: asList(value?.years),
      };
    },
  });
}

/** Live total of titles in the library (MISSION-146), for the status bar.
    Keyed under the `media.list` family so every existing list invalidation
    (add / delete / import / merge / bulk) refreshes it automatically. */
export function useMediaCountQuery() {
  return useQuery({
    queryKey: queryKeys.media.count(),
    queryFn: () => media_count(),
  });
}

/** Read the full aggregate for one media (MISSION-042). */
export function useMediaDetailQuery(id: string) {
  return useQuery({
    queryKey: queryKeys.media.detail(id),
    queryFn: () => media_get({ id }),
  });
}

/**
 * MISSION-061 — refresh provider-owned metadata from the title's provider and
 * surface the diff. Invalidates the detail row plus every list/facet/dashboard
 * fan-out so refreshed fields propagate everywhere.
 */
export function useEnrichMedia() {
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: (mediaId: string) => media_enrich({ mediaId: mediaId }),
    onSuccess: async () => {
      await queryClient.invalidateQueries({ queryKey: queryKeys.media.lists() });
      await queryClient.invalidateQueries({ queryKey: queryKeys.media.facets() });
      await queryClient.invalidateQueries({ queryKey: queryKeys.dashboard.all() });
    },
  });
}

/** Read the content tree of one media (MISSION-046). */
export function useMediaNodesQuery(id: string) {
  return useQuery({
    queryKey: queryKeys.media.nodes(id),
    queryFn: () => media_nodes({ id }),
  });
}

/**
 * MISSION-062 — batch-resolve cover/banner assets so the grid/list surfaces a
 * cached `local_path` (for `convertFileSrc`) or a fallback status. The key
 * serializes the sorted, de-duped id set, so re-renders with the same batch hit
 * the cache; empty batches resolve to nothing (no IPC round-trip).
 */
export function useAssetViews(assetIds: string[]) {
  const ids = useMemo(() => [...new Set(assetIds.filter((id) => id !== ""))].sort(), [assetIds]);
  return useQuery({
    queryKey: queryKeys.media.assets(ids.join("|")),
    queryFn: async () => asList(await assets_resolve({ assetIds: ids })),
    enabled: ids.length > 0,
  });
}

/**
 * MISSION-047 — progress actions for the content tree.
 *
 * Both actions apply an optimistic state to the nodes cache immediately, roll
 * the cache back if the IPC write rejects, and — for ranges — reconcile the
 * cache with the server-returned affected ids after the write succeeds so the
 * exact boundary never drifts.
 */
export function useNodeProgress(mediaId: string) {
  const { t } = useTranslation();
  const queryClient = useQueryClient();
  const toast = useToast();
  const key = queryKeys.media.nodes(mediaId);

  const commit = (nodeIds: string[], state: string | null) => {
    const previous = queryClient.getQueryData<ContentNode[]>(key) ?? [];
    queryClient.setQueryData(key, setNodeState(previous, new Set(nodeIds), state));
    return previous;
  };

  const markNode = async (nodeId: string, state: string) => {
    const previous = commit([nodeId], state);
    try {
      await node_progress_set({ nodeId: nodeId, nodeState: state });
      await invalidateLibrary(queryClient);
    } catch {
      queryClient.setQueryData(key, previous);
      toast.error({ title: t("progress.setErrorToast") });
    }
  };

  const markRange = async (fromId: string, toId: string, state: string, rangeIds: string[]) => {
    const previous = commit(rangeIds, state);
    try {
      const affected = await node_progress_range({
        mediaId: mediaId,
        fromId: fromId,
        toId: toId,
        nodeState: state,
      });
      queryClient.setQueryData(key, setNodeState(previous, new Set(affected), state));
      await invalidateLibrary(queryClient);
    } catch {
      queryClient.setQueryData(key, previous);
      toast.error({ title: t("progress.rangeErrorToast") });
    }
  };

  return { markNode, markRange };
}

/** Immutably set `state` on every matching node id, recursing into children. */
function setNodeState(nodes: ContentNode[], ids: Set<string>, state: string | null): ContentNode[] {
  let changed = false;
  const next = nodes.map((node) => {
    const children = setNodeState(node.children, ids, state);
    if (ids.has(node.id) || children !== node.children) changed = true;
    return ids.has(node.id) ? { ...node, children, state } : { ...node, children };
  });
  return changed ? next : nodes;
}
