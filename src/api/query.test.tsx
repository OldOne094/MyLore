import { beforeEach, describe, expect, it, vi } from "vitest";

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(),
}));

import { invoke } from "@tauri-apps/api/core";
import { queryKeys } from "@/api";
import { createQueryClient } from "@/api/queryClient";

beforeEach(() => {
  vi.mocked(invoke).mockReset();
});

describe("query client", () => {
  it("applies local-first query defaults", () => {
    const client = createQueryClient();
    const options = client.getDefaultOptions().queries ?? {};
    expect(options.retry).toBe(false);
    expect(options.staleTime).toBe(60_000);
    expect(options.refetchOnWindowFocus).toBe(false);
    expect(client.getDefaultOptions().mutations?.retry).toBe(false);
  });
});

describe("library refresh", () => {
  it("marks everything derived from the library stale after any write", async () => {
    const client = createQueryClient();
    const derived = [
      queryKeys.media.detail("m-1"),
      queryKeys.stats.summary(),
      queryKeys.calendar.month(2026, 1),
      queryKeys.recap.year(2026),
      queryKeys.collection.members("c-1"),
      queryKeys.search.local("dune"),
    ];
    const untouched = [
      queryKeys.media.assets("a-1"),
      queryKeys.search.external("dune", null),
      queryKeys.settings.providers(),
    ];
    for (const key of [...derived, ...untouched]) client.setQueryData(key, "cached");

    await client
      .getMutationCache()
      .build(client, { mutationFn: () => Promise.resolve() })
      .execute(undefined);

    for (const key of derived) expect(client.getQueryState(key)?.isInvalidated, key[0]).toBe(true);
    for (const key of untouched) expect(client.getQueryState(key)?.isInvalidated).toBe(false);
  });
});

describe("query keys", () => {
  it("builds namespaced, fan-out friendly keys", () => {
    expect(queryKeys.media.all()).toEqual(["media"]);
    expect(queryKeys.media.list({ pub_status: "watching" })).toEqual([
      "media",
      "list",
      { pub_status: "watching" },
    ]);
    expect(queryKeys.media.detail("m-7")).toEqual(["media", "detail", "m-7"]);
    expect(queryKeys.review.list()).toEqual(["review", "list"]);
  });
});
