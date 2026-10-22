import { describe, expect, it } from "vitest";
import { asList } from "./asList";

describe("asList", () => {
  it("passes a real array through unchanged", () => {
    const rows = [{ id: "a" }];
    expect(asList(rows)).toBe(rows);
  });

  it("turns any non-array reply into an empty list", () => {
    // The generated wrappers claim `T[]`, so a lying backend is the case that
    // used to reach `.map`/`.reduce` and take a page down (MISSION-157).
    for (const value of [null, undefined, {}, "rows", 42, { 0: "a", length: 1 }]) {
      expect(asList(value as unknown as unknown[])).toEqual([]);
    }
  });
});
