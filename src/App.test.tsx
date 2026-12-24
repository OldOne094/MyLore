import { beforeEach, describe, expect, it, afterEach, vi } from "vitest";
import { render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { createMemoryRouter, RouterProvider } from "react-router";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { ThemeProvider } from "@/themes/ThemeProvider";
import { ToastProvider } from "@/components/ui";
import { PreferencesProvider } from "@/preferences/PreferencesProvider";
import { appRoutes } from "@/routes";
import "@/i18n";
import i18n from "@/i18n";

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(),
}));

import { invoke } from "@tauri-apps/api/core";

function renderApp(initialEntry = "/") {
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  const router = createMemoryRouter(appRoutes, { initialEntries: [initialEntry] });
  return render(
    <QueryClientProvider client={client}>
      <ThemeProvider>
        <PreferencesProvider>
          <ToastProvider>
            <RouterProvider router={router} />
          </ToastProvider>
        </PreferencesProvider>
      </ThemeProvider>
    </QueryClientProvider>,
  );
}

const EMPTY_STATS = {
  total: 0,
  status_counts: [],
  content_type_counts: [],
  rating_counts: [],
  avg_rating: null,
  favorites: 0,
  completed_media: 0,
  completion_rate: null,
  avg_percent: null,
  consumed_minutes: 0,
  consumed_hours: 0,
  consumed_pages: 0,
  year_counts: [],
};

beforeEach(() => {
  vi.mocked(invoke).mockImplementation((cmd: string) => {
    if (cmd === "dashboard_summary") {
      return Promise.resolve({ continue_watching: [], recently_completed: [], recently_added: [] });
    }
    if (cmd === "stats_summary") {
      return Promise.resolve(EMPTY_STATS);
    }
    if (cmd === "app_health") {
      return Promise.resolve({ database_ok: true });
    }
    if (cmd === "backup_list") {
      return Promise.resolve([]);
    }
    if (cmd === "reading_recap") {
      return Promise.resolve({
        year: new Date().getFullYear(),
        by_month: Array.from({ length: 12 }, () => ({ pages: 0, chapters: 0 })),
        totals: { pages: 0, chapters: 0, finished: 0 },
        mood_counts: [],
        pace_counts: [],
        format_counts: [],
      });
    }
    return Promise.resolve([]);
  });
});

afterEach(async () => {
  vi.mocked(invoke).mockReset();
  localStorage.clear();
  document.documentElement.removeAttribute("data-theme");
  document.documentElement.removeAttribute("dir");
  document.documentElement.removeAttribute("lang");
  await i18n.changeLanguage("en");
});

describe("App shell", () => {
  it("redirects the root to the first nav section", async () => {
    renderApp("/");
    expect(await screen.findByText(i18n.t("dashboard.emptyTitle"))).toBeInTheDocument();
  });

  it("navigates between sections via the top bar", async () => {
    const user = userEvent.setup();
    renderApp("/library");
    await user.click(screen.getByRole("link", { name: "Stats" }));
    expect(await screen.findByText("No stats yet")).toBeInTheDocument();
  });

  it("highlights the active nav item", async () => {
    renderApp("/library");
    expect(screen.getByRole("link", { name: "Library" })).toHaveAttribute("aria-current", "page");
  });

  it("opens the main menu on M and closes on a choice", async () => {
    const user = userEvent.setup();
    renderApp("/library");
    await user.keyboard("m");
    const menu = screen.getByRole("dialog");
    expect(within(menu).getByText("0 titles")).toBeInTheDocument();
    expect(within(menu).getByRole("link", { name: "Library" })).toHaveFocus();

    await user.click(within(menu).getByRole("link", { name: "Trash" }));
    expect(screen.queryByRole("dialog")).not.toBeInTheDocument();
    expect(screen.getByRole("heading", { level: 1, name: "Trash" })).toBeInTheDocument();
  });

  it("switches the theme from Settings", async () => {
    const user = userEvent.setup();
    renderApp("/settings");
    await user.click(await screen.findByRole("button", { name: "Dark" }));
    expect(document.documentElement.getAttribute("data-theme")).toBe("dark");
  });

  it("switches the language to Arabic with RTL", async () => {
    const user = userEvent.setup();
    renderApp("/settings");
    await user.click(await screen.findByRole("button", { name: "ع" }));
    expect(await screen.findByRole("link", { name: "المكتبة" })).toBeInTheDocument();
    expect(document.documentElement.getAttribute("dir")).toBe("rtl");
    expect(document.documentElement.getAttribute("lang")).toBe("ar");
  });

  it("switches the language to Spanish from Settings (MISSION-163)", async () => {
    const user = userEvent.setup();
    renderApp("/settings");
    await user.click(await screen.findByRole("button", { name: "ES" }));
    expect(await screen.findByRole("link", { name: "Biblioteca" })).toBeInTheDocument();
    expect(document.documentElement.getAttribute("dir")).toBe("ltr");
    expect(document.documentElement.getAttribute("lang")).toBe("es");
  });
});
