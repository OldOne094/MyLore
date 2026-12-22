import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { ThemeProvider } from "@/themes/ThemeProvider";
import { ProfileProvider } from "@/profile/ProfileContext";
import { ToastProvider } from "@/components/ui";
import { MemoryRouter, Route, Routes } from "react-router";
import "@/i18n";
import i18n from "@/i18n";
import type { ReadingRecap, StatsView } from "@/api";

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(),
}));

import { invoke } from "@tauri-apps/api/core";
import { StatsPage } from "./StatsPage";

function stats(overrides: Partial<StatsView> = {}): StatsView {
  return {
    total: 4,
    status_counts: [
      { key: "completed", count: 2 },
      { key: "in_progress", count: 2 },
    ],
    content_type_counts: [
      { key: "anime", count: 2 },
      { key: "book", count: 2 },
    ],
    rating_counts: [
      { key: "9", count: 1 },
      { key: "8", count: 1 },
    ],
    avg_rating: 8.5,
    favorites: 1,
    completed_media: 2,
    completion_rate: 0.5,
    avg_percent: 62,
    consumed_minutes: 150,
    consumed_hours: 2.5,
    consumed_pages: 320,
    year_counts: [{ key: "2011", count: 3 }],
    ...overrides,
  };
}

function emptyReadingRecap(): ReadingRecap {
  return {
    year: new Date().getFullYear(),
    by_month: Array.from({ length: 12 }, () => ({ pages: 0, chapters: 0 })),
    totals: { pages: 0, chapters: 0, finished: 0 },
    mood_counts: [],
    pace_counts: [],
    format_counts: [],
  };
}

function wrap(response: unknown) {
  vi.mocked(invoke).mockImplementation((cmd: string) => {
    if (cmd === "stats_summary") return Promise.resolve(response);
    if (cmd === "reading_recap") return Promise.resolve(emptyReadingRecap());
    return Promise.resolve([]);
  });
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  return render(
    <ThemeProvider>
      <ProfileProvider>
        <ToastProvider>
          <QueryClientProvider client={client}>
            <MemoryRouter initialEntries={["/stats"]}>
              <Routes>
                <Route path="/stats" element={<StatsPage />} />
                <Route path="*" element={<div>FALLBACK</div>} />
              </Routes>
            </MemoryRouter>
          </QueryClientProvider>
        </ToastProvider>
      </ProfileProvider>
    </ThemeProvider>,
  );
}

function chartSection(title: string) {
  const heading = screen.getByRole("heading", { name: title });
  const section = heading.closest("section");
  if (!section) throw new Error(`no section for ${title}`);
  return section;
}

beforeEach(() => {
  vi.mocked(invoke).mockReset();
});

afterEach(async () => {
  vi.mocked(invoke).mockReset();
  await i18n.changeLanguage("en");
});

describe("StatsPage", () => {
  it("renders stat cards with tabular values", async () => {
    wrap(stats());
    expect(await screen.findByText("Titles tracked")).toBeInTheDocument();
    expect(screen.getByText("4")).toBeInTheDocument();
    expect(screen.getByText("50%")).toBeInTheDocument();
    expect(screen.getByText("8.5")).toBeInTheDocument();
    expect(screen.getByText("2.5")).toBeInTheDocument();
    expect(screen.getByText("320")).toBeInTheDocument();
  });

  it("renders the four distribution charts with counts", async () => {
    wrap(stats());
    expect(await screen.findByRole("heading", { name: "By status" })).toBeInTheDocument();
    expect(screen.getByRole("heading", { name: "By content type" })).toBeInTheDocument();
    expect(screen.getByRole("heading", { name: "By rating" })).toBeInTheDocument();
    expect(screen.getByRole("heading", { name: "By release year" })).toBeInTheDocument();

    const status = chartSection("By status");
    expect(within(status).getByText("Completed")).toBeInTheDocument();
    expect(within(status).getByText("In progress")).toBeInTheDocument();

    const types = chartSection("By content type");
    expect(within(types).getByText("Anime")).toBeInTheDocument();
    expect(within(types).getByText("Book")).toBeInTheDocument();
  });

  it("shows a calm empty state when nothing is tracked", async () => {
    wrap(stats({ total: 0 }));
    expect(await screen.findByText("No stats yet")).toBeInTheDocument();
  });

  it("surfaces an error with retry when the summary fails", async () => {
    const user = userEvent.setup();
    vi.mocked(invoke).mockRejectedValueOnce(new Error("boom"));
    wrap(stats());
    expect(await screen.findByText("Couldn't load your stats")).toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: "Retry" }));
    expect(await screen.findByText("Titles tracked")).toBeInTheDocument();
  });

  /// code-review: the share card printed the completion rate as a raw fraction
  /// (0.5%) and labelled the top content type as "Top genre".
  it("exports the card with a percentage completion rate and a top-type chip", async () => {
    const drawn: string[] = [];
    const ctx = {
      scale: vi.fn(),
      createLinearGradient: vi.fn(() => ({ addColorStop: vi.fn() })),
      beginPath: vi.fn(),
      moveTo: vi.fn(),
      arcTo: vi.fn(),
      closePath: vi.fn(),
      fill: vi.fn(),
      arc: vi.fn(),
      fillText: (text: string) => {
        drawn.push(text);
      },
      measureText: (text: string) => ({ width: text.length * 8 }),
      fillStyle: "",
      font: "",
      textBaseline: "",
      textAlign: "",
    };
    const originalGetContext = HTMLCanvasElement.prototype.getContext;
    const originalToBlob = HTMLCanvasElement.prototype.toBlob;
    const originalClick = HTMLAnchorElement.prototype.click;
    HTMLCanvasElement.prototype.getContext = vi.fn(
      () => ctx,
    ) as unknown as typeof originalGetContext;
    HTMLCanvasElement.prototype.toBlob = vi.fn((callback: BlobCallback) => {
      callback(new Blob(["x"], { type: "image/png" }));
    }) as unknown as typeof originalToBlob;
    HTMLAnchorElement.prototype.click = vi.fn() as unknown as typeof originalClick;
    Object.defineProperty(URL, "createObjectURL", { value: () => "blob:x", configurable: true });
    Object.defineProperty(URL, "revokeObjectURL", { value: () => {}, configurable: true });

    try {
      wrap(stats());
      await screen.findByText("Titles tracked");
      await userEvent.click(screen.getByRole("button", { name: "Export as image" }));

      expect(drawn).toContain("50%");
      expect(drawn).toContain("Top type: Anime");
      expect(drawn).not.toContain("Top genre: anime");
    } finally {
      HTMLCanvasElement.prototype.getContext = originalGetContext;
      HTMLCanvasElement.prototype.toBlob = originalToBlob;
      HTMLAnchorElement.prototype.click = originalClick;
      delete (URL as unknown as { createObjectURL?: unknown }).createObjectURL;
      delete (URL as unknown as { revokeObjectURL?: unknown }).revokeObjectURL;
    }
  });
});
