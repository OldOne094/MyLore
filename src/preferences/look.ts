/* How the window looks and moves, as the user set it. Applied as CSS variables
   on <html>, so a change shows at once everywhere (see global.css). */

export type Motion = "full" | "calm" | "off";
export type HomeShelf = "continue" | "added" | "completed";

export interface Look {
  motion: Motion;
  /** 3D strength, 0–150 %. */
  depth: number;
  /** Size of covers, 75–140 %. */
  covers: number;
  /** Roundness of covers, 0–28 px. */
  corners: number;
  /** Strength of the background art, 0–100 %. */
  art: number;
  /** One colour for the room, or null to take each cover's own. */
  hue: number | null;
  hiddenShelves: HomeShelf[];
}

export const HOME_SHELVES: HomeShelf[] = ["continue", "added", "completed"];

export const DEFAULT_LOOK: Look = {
  motion: "full",
  depth: 100,
  covers: 100,
  corners: 8,
  art: 75,
  hue: null,
  hiddenShelves: [],
};

export const LOOK_RANGES = {
  depth: [0, 150],
  covers: [75, 140],
  corners: [0, 28],
  art: [0, 100],
} as const;

/** One-press starting points; what they leave out stays as it is. */
export const LOOK_PRESETS: Record<"cinema" | "calm" | "flat", Partial<Look>> = {
  cinema: { motion: "full", depth: 130, covers: 110, corners: 8, art: 100 },
  calm: { motion: "calm", depth: 60, covers: 100, corners: 12, art: 50 },
  flat: { motion: "off", depth: 0, covers: 90, corners: 4, art: 25 },
};

/** Stored data may come from another version: keep what is valid. */
export function parseLook(value: unknown): Look {
  const stored = (typeof value === "object" && value !== null ? value : {}) as Partial<Look>;
  const look = { ...DEFAULT_LOOK };
  if (stored.motion === "calm" || stored.motion === "off") look.motion = stored.motion;
  for (const [key, [min, max]] of Object.entries(LOOK_RANGES)) {
    const field = key as keyof typeof LOOK_RANGES;
    const number = stored[field];
    if (Number.isFinite(number)) look[field] = Math.min(max, Math.max(min, number as number));
  }
  if (Number.isFinite(stored.hue)) look.hue = Math.min(359, Math.max(0, stored.hue as number));
  if (Array.isArray(stored.hiddenShelves)) {
    look.hiddenShelves = HOME_SHELVES.filter((shelf) => stored.hiddenShelves?.includes(shelf));
  }
  return look;
}

export function applyLook(look: Look) {
  const root = document.documentElement;
  root.dataset.motion = look.motion;
  root.style.setProperty("--depth", String(look.depth / 100));
  root.style.setProperty("--cover-scale", String(look.covers / 100));
  root.style.setProperty("--corner", `${look.corners}px`);
  root.style.setProperty("--art", String(look.art / 100));
}

/** Whether decorative motion should run at all right now. */
export function motionAllowed(): boolean {
  return (
    document.documentElement.dataset.motion !== "off" &&
    !window.matchMedia?.("(prefers-reduced-motion: reduce)").matches
  );
}
