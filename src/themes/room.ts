import type { ResolvedTheme } from "./theme";

/* The room: the whole window takes the hue of the title being looked at. Only
   hue and saturation come from the cover — every lightness is fixed per theme,
   so text stays readable whatever the art looks like (see room.test.ts). */

export interface RoomColor {
  /** 0–360 */
  hue: number;
  /** 0–1 */
  saturation: number;
}

const LIGHTNESS: Record<ResolvedTheme, Record<string, number>> = {
  dark: {
    "--bg-base": 12,
    "--bg-surface": 16,
    "--bg-raised": 18.5,
    "--bg-hover": 22,
    "--border-subtle": 25,
    "--border-strong": 36,
  },
  light: {
    "--bg-base": 94,
    "--bg-surface": 98,
    "--bg-raised": 99,
    "--bg-hover": 89,
    "--border-subtle": 85,
    "--border-strong": 72,
  },
};
const HUE_BINS = 24;
const MAX_SATURATION: Record<ResolvedTheme, number> = { dark: 0.45, light: 0.35 };

/** Surface colours for a room, as CSS custom properties. */
export function roomTokens(room: RoomColor, theme: ResolvedTheme): Record<string, string> {
  const saturation = Math.min(room.saturation, MAX_SATURATION[theme]) * 100;
  return Object.fromEntries(
    Object.entries(LIGHTNESS[theme]).map(([token, lightness]) => [
      token,
      `hsl(${Math.round(room.hue)} ${Math.round(saturation)}% ${lightness}%)`,
    ]),
  );
}

/** The colour of a title without art: always the same one for the same name. */
export function clothHue(title: string): number {
  let hash = 0;
  for (const letter of title) hash = (hash * 31 + letter.codePointAt(0)!) >>> 0;
  return hash % 360;
}

/** The colour an image reads as: its strongest hue, not an average — teal sky
    over orange hills averages to mud. `null` for black-and-white art. */
export function roomColorOf(pixels: Uint8ClampedArray): RoomColor | null {
  const bins = new Float64Array(HUE_BINS);
  let total = 0;
  for (let i = 0; i < pixels.length; i += 4) {
    const [r, g, b] = [pixels[i] / 255, pixels[i + 1] / 255, pixels[i + 2] / 255];
    const max = Math.max(r, g, b);
    const chroma = max - Math.min(r, g, b);
    if (chroma === 0) continue;
    const sector =
      max === r
        ? ((g - b) / chroma + 6) % 6
        : max === g
          ? (b - r) / chroma + 2
          : (r - g) / chroma + 4;
    bins[Math.floor((sector / 6) * HUE_BINS) % HUE_BINS] += chroma;
    total += chroma;
  }
  if (total / (pixels.length / 4) < 0.04) return null;

  const at = (index: number) => bins[(index + HUE_BINS) % HUE_BINS];
  const strength = (index: number) => at(index - 1) + at(index) + at(index + 1);
  let peak = 0;
  for (let index = 1; index < HUE_BINS; index += 1) {
    if (strength(index) > strength(peak)) peak = index;
  }
  const lean = (at(peak + 1) - at(peak - 1)) / strength(peak);
  return {
    hue: (((peak + 0.5 + lean) * 360) / HUE_BINS + 360) % 360,
    saturation: Math.min(1, 0.25 + strength(peak) / (pixels.length / 4)),
  };
}
