/* MISSION-113 — Shared chart theming. Reads colors from CSS custom properties
   (design tokens) so charts follow the active theme + accent automatically.
   No React context dependency — safe for any rendering environment. */

export function useChartTheme() {
  return {
    grid: "var(--border-subtle)",
    tick: {
      fill: "var(--text-secondary)",
      fontSize: 11,
    },
    tooltip: {
      backgroundColor: "var(--bg-raised)",
      border: "1px solid var(--border-subtle)",
      borderRadius: 8,
      color: "var(--text-primary)",
      fontSize: 12,
    },
    accent: "var(--accent)",
    accentSoft: "var(--accent-soft)",
    ok: "var(--ok)",
    info: "var(--info)",
    warn: "var(--warn)",
    danger: "var(--danger)",
    isRTL: typeof document !== "undefined" && document.documentElement.dir === "rtl",
  };
}

/** Resolve a CSS variable to its computed value for SVG fill/stroke attrs. */
export function cssVar(name: string): string {
  if (typeof window === "undefined") return "#b4541f";
  return getComputedStyle(document.documentElement).getPropertyValue(name).trim() || "#b4541f";
}
