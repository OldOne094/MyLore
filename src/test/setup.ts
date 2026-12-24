import "@testing-library/jest-dom/vitest";
import { afterEach, vi } from "vitest";
import { cleanup } from "@testing-library/react";

// Tauri event transport is unavailable in jsdom; suites that render surfaces
// subscribing to backend events (e.g. the AniList OAuth listener) get a no-op.
vi.mock("@tauri-apps/api/event", () => ({
  listen: vi.fn(() => Promise.resolve(() => undefined)),
  emit: vi.fn(),
}));

// MISSION-113 — Recharts stub for jsdom (needs real DOM layout).
vi.mock("recharts", () => ({
  ResponsiveContainer: () => null,
  AreaChart: () => null,
  BarChart: () => null,
  PieChart: () => null,
  Area: () => null,
  Bar: () => null,
  Pie: () => null,
  Cell: () => null,
  CartesianGrid: () => null,
  XAxis: () => null,
  YAxis: () => null,
  Tooltip: () => null,
}));

// Radix positioning primitives inquire element size in jsdom.
class ResizeObserverMock {
  observe() {}
  unobserve() {}
  disconnect() {}
}

globalThis.ResizeObserver ??= ResizeObserverMock as unknown as typeof ResizeObserver;

// Radix Toast tracks pointer capture; jsdom elements lack hasPointerCapture.
if (!Element.prototype.hasPointerCapture) {
  Element.prototype.hasPointerCapture = () => false;
}
if (!Element.prototype.setPointerCapture) {
  Element.prototype.setPointerCapture = () => {};
}
if (!Element.prototype.releasePointerCapture) {
  Element.prototype.releasePointerCapture = () => {};
}

// @tanstack/react-virtual reads the scroll container's offsetHeight to size its
// viewport and returns an empty range when it measures 0 (jsdom has no layout).
// Report a viewport height for the library's scroll container, the import
// preview list, and an estimate for virtualized rows so windowing behaves like
// a real browser in tests.
Object.defineProperty(HTMLElement.prototype, "offsetHeight", {
  configurable: true,
  get(this: HTMLElement) {
    if (this.dataset.libraryScroll !== undefined) {
      return 800;
    }
    if (this.getAttribute("role") === "list" && this.dataset.importPreview !== undefined) {
      return 800;
    }
    if (this.dataset.index !== undefined) {
      return 320;
    }
    return 0;
  },
});

// The library's shelf view windows sideways, by the same container's width.
Object.defineProperty(HTMLElement.prototype, "offsetWidth", {
  configurable: true,
  get(this: HTMLElement) {
    return this.dataset.libraryScroll !== undefined ? 1200 : 0;
  },
});

afterEach(() => {
  cleanup();
  // The library remembers its view and filters between visits.
  sessionStorage.clear();
  localStorage.clear();
});
