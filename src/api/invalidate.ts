import type { QueryClient } from "@tanstack/react-query";
import { queryKeys } from "./queryKeys";

/* Library data is derived from itself everywhere: one chapter marked read moves
   the shelf, the dashboard, the statistics, the calendar and the recap. Listing
   the affected screens per write kept missing some, so every write refreshes all
   of them. Queries are local SQLite reads and only mounted ones run again. */

/** Refetch everything computed from the library. Leaves out what a library
    write cannot change: image files, provider searches, import previews,
    settings, tasks and groups. */
export async function invalidateLibrary(queryClient: QueryClient): Promise<void> {
  const [mediaRoot, assets] = queryKeys.media.assets("");
  const [searchRoot, local] = queryKeys.search.local("");
  const derived = new Set<unknown>([
    queryKeys.dashboard.all()[0],
    queryKeys.tracking.all()[0],
    queryKeys.review.all()[0],
    queryKeys.collection.all()[0],
    queryKeys.stats.all()[0],
    queryKeys.calendar.all()[0],
    queryKeys.recap.all()[0],
    queryKeys.readingRecap.all()[0],
    queryKeys.readingLog.all()[0],
    queryKeys.trash.all()[0],
  ]);
  await queryClient.invalidateQueries({
    predicate: ({ queryKey: [root, scope] }) =>
      derived.has(root) ||
      (root === mediaRoot && scope !== assets) ||
      (root === searchRoot && scope === local),
  });
}
