import { describe, expect, it } from "vitest";
import { nearestInDirection } from "./spatial";

const box = (left: number, top: number, width = 100, height = 150) => ({
  left,
  top,
  right: left + width,
  bottom: top + height,
});

describe("nearestInDirection", () => {
  const from = box(200, 200);

  it("takes the next box on the same line, not a closer one on another line", () => {
    const boxes = [box(320, 400), box(440, 200), box(320, 210)];
    expect(nearestInDirection(from, boxes, "right")).toBe(2);
    expect(nearestInDirection(from, [boxes[0]], "right")).toBe(-1);
  });

  it("prefers what is straight ahead when moving up or down", () => {
    expect(nearestInDirection(from, [box(600, 380), box(210, 420)], "down")).toBe(1);
    expect(nearestInDirection(from, [box(600, 380)], "down")).toBe(0);
    expect(nearestInDirection(from, [box(200, 420)], "up")).toBe(-1);
  });
});
