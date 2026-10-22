/* MISSION-059 — Discover feature data layer. External (provider) search over
   the coordinator, keyed under `search.external` so repeated queries hit the
   cache. MISSION-060 adds the import-from-provider mutation, which resolves to
   the media owning the title (new or pre-existing). */

import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { import_provider, search_external } from "@/api";
import { queryKeys } from "@/api";
import { asList } from "@/lib/asList";

/** A provider-search reply is an object of lists; normalise each array here so
    a wrong-shaped payload cannot reach `.reduce`/`.map` in Discover — the
    same crash class as MISSION-157. */
async function fetchExternalSearch(query: string, contentType: string | null) {
  const value = await search_external({ query: query, contentType: contentType });
  return {
    local: asList(value?.local),
    groups: asList(value?.groups).map((group) => ({
      ...group,
      hits: asList(group?.hits),
    })),
    failures: asList(value?.failures),
  };
}

/** Search providers by query (optionally narrowed to one content type). */
export function useDiscoverSearchQuery(query: string, contentType: string | null) {
  const trimmed = query.trim();
  return useQuery({
    queryKey: queryKeys.search.external(trimmed, contentType),
    queryFn: () => fetchExternalSearch(trimmed, contentType),
    enabled: trimmed.length > 0,
    staleTime: 60_000,
  });
}

/** Import one provider hit (provider + provider_id). On success the library,
 *  dashboard and facets are refreshed so the new title shows up everywhere. */
export function useImportProvider() {
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: (input: { provider: string; providerId: string }) =>
      import_provider({ provider: input.provider, providerId: input.providerId }),
    onSuccess: async () => {
      await Promise.all([
        queryClient.invalidateQueries({ queryKey: queryKeys.media.lists() }),
        queryClient.invalidateQueries({ queryKey: queryKeys.media.facets() }),
        queryClient.invalidateQueries({ queryKey: queryKeys.media.details() }),
        queryClient.invalidateQueries({ queryKey: queryKeys.dashboard.all() }),
      ]);
    },
  });
}
