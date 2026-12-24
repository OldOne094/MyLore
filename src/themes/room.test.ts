import { readFileSync } from "node:fs";
import { join } from "node:path";
import { describe, expect, it } from "vitest";
import { clothHue, roomColorOf, roomTokens } from "./room";

const css = readFileSync(join(__dirname, "../design-tokens/tokens.css"), "utf8");

function rgb(color: string): number[] {
  if (color.startsWith("#")) return [1, 3, 5].map((i) => parseInt(color.slice(i, i + 2), 16) / 255);
  const [h, s, l] = [...color.matchAll(/[\d.]+/g)].map(Number);
  const a = (s / 100) * Math.min(l / 100, 1 - l / 100);
  return [0, 8, 4].map((n) => {
    const k = (n + h / 30) % 12;
    return l / 100 - a * Math.max(-1, Math.min(k - 3, 9 - k, 1));
  });
}

function luminance(color: string): number {
  const [r, g, b] = rgb(color).map((c) =>
    c <= 0.03928 ? c / 12.92 : ((c + 0.055) / 1.055) ** 2.4,
  );
  return 0.2126 * r + 0.7152 * g + 0.0722 * b;
}

function contrast(a: string, b: string): number {
  const [dark, light] = [luminance(a), luminance(b)].sort((x, y) => x - y);
  return (light + 0.05) / (dark + 0.05);
}

describe("room colours", () => {
  it("gives a title without art a colour of its own, always the same", () => {
    expect(clothHue("رواية: الظل")).toBe(clothHue("رواية: الظل"));
    expect(clothHue("Berserk")).not.toBe(clothHue("Vagabond"));
    // White lettering on the lightest part of the cloth, at every hue.
    for (let hue = 0; hue < 360; hue += 10) {
      expect(contrast("#ffffff", `hsl(${hue} 48% 27%)`)).toBeGreaterThan(4.5);
    }
  });

  it("keep every text tier and the accent readable at any hue", () => {
    for (const theme of ["light", "dark"] as const) {
      const block = css.slice(css.indexOf(`:root[data-theme="${theme}"] {\n  --bg-base`));
      const token = (name: string) =>
        new RegExp(`--${name}:\\s*(#[0-9a-f]{6})`, "i").exec(block)![1];
      for (let hue = 0; hue < 360; hue += 10) {
        const room = roomTokens({ hue, saturation: 1 }, theme);
        for (const text of ["text-primary", "text-secondary", "text-tertiary", "accent"]) {
          for (const surface of ["--bg-base", "--bg-surface"]) {
            expect(
              contrast(token(text), room[surface]),
              `${theme} ${text} on ${surface} at hue ${hue}`,
            ).toBeGreaterThanOrEqual(4.5);
          }
        }
      }
    }
  });

  it("take the strongest hue of a cover instead of mixing opposites", () => {
    const pixels = (...colors: number[][]) =>
      new Uint8ClampedArray(colors.flatMap((color) => [...color, 255]));
    const red = roomColorOf(pixels([200, 0, 20], [200, 20, 0], [0, 90, 90], [90, 90, 90]));
    expect(Math.min(red!.hue, 360 - red!.hue)).toBeLessThan(10);
    expect(roomColorOf(pixels([20, 20, 20], [240, 240, 240]))).toBeNull();
  });
});
