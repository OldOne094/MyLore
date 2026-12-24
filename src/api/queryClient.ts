import { MutationCache, QueryClient } from "@tanstack/react-query";
import { invalidateLibrary } from "./invalidate";

/* MISSION-035 — Query client defaults. Local-first: domain data lives in
   SQLite behind IPC commands, so queries are cheap (short staleTime is safe),
   retries are pointless for domain errors, and refetch-on-window-focus is off. */

export function createQueryClient(): QueryClient {
  const client: QueryClient = new QueryClient({
    // Settled, not succeeded: it runs after a hook seeded its own cache entry,
    // and a write that failed halfway may still have changed something.
    mutationCache: new MutationCache({ onSettled: () => void invalidateLibrary(client) }),
    defaultOptions: {
      queries: {
        staleTime: 60_000,
        gcTime: 5 * 60_000,
        retry: false,
        refetchOnWindowFocus: false,
      },
      mutations: {
        retry: false,
      },
    },
  });
  return client;
}

export const queryClient = createQueryClient();
