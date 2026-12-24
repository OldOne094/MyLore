import { useMutation, useQuery, useQueryClient, type QueryClient } from "@tanstack/react-query";
import {
  invalidateLibrary,
  queryKeys,
  reading_history,
  reading_log_folder,
  reading_log_resolve,
  reading_log_set_folder,
  reading_log_sync,
  type LogSyncReport,
} from "@/api";
import { asList } from "@/lib/asList";

/* The library updating itself from the user's e-reader. NovelReader drops one
   file per book into a folder; everything here follows from its last sync. */

/** Read the folder and apply what changed. Kept out of `useMutation` so the
    silent sync on every return to the window refreshes nothing when there is
    no news. */
export async function syncReadingLog(queryClient: QueryClient): Promise<LogSyncReport> {
  const raw = await reading_log_sync();
  const report: LogSyncReport = {
    added: asList(raw?.added),
    updated: asList(raw?.updated),
    questions: asList(raw?.questions),
    failed: asList(raw?.failed),
  };
  queryClient.setQueryData(queryKeys.settings.readingLogReport(), report);
  if (report.added.length + report.updated.length > 0) await invalidateLibrary(queryClient);
  return report;
}

/** What the last sync did; undefined before the first one. */
export function useSyncReport() {
  return useQuery<LogSyncReport>({
    queryKey: queryKeys.settings.readingLogReport(),
    queryFn: () => Promise.reject(new Error("written by syncReadingLog")),
    enabled: false,
    gcTime: Infinity,
  }).data;
}

export function useReadingLogFolder() {
  return useQuery({
    queryKey: queryKeys.settings.readingLogFolder(),
    queryFn: async () => {
      const folder: unknown = await reading_log_folder();
      return typeof folder === "string" ? folder : null;
    },
  });
}

/** Choose the folder (and sync it at once), or `null` to stop. */
export function useSetReadingLogFolder() {
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: async (path: string | null) => {
      await reading_log_set_folder({ path });
      queryClient.setQueryData(queryKeys.settings.readingLogFolder(), path);
      return syncReadingLog(queryClient);
    },
  });
}

/** Answer "is this the same title?", then let the sync apply the answer. */
export function useResolveLogQuestion() {
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: async (answer: { sourceId: string; mediaId: string | null }) => {
      await reading_log_resolve(answer);
      return syncReadingLog(queryClient);
    },
  });
}

/** Sessions of one title, or of the whole library with `null`. */
export function useReadingHistory(mediaId: string | null) {
  return useQuery({
    queryKey: queryKeys.readingLog.history(mediaId),
    queryFn: () => reading_history({ mediaId }),
  });
}
