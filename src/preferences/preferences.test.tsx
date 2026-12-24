import { describe, expect, it, afterEach, beforeEach, vi } from "vitest";
import { render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { createMemoryRouter, RouterProvider } from "react-router";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { ThemeProvider } from "@/themes/ThemeProvider";
import { ToastProvider } from "@/components/ui";
import { PreferencesProvider } from "@/preferences/PreferencesProvider";
import { getPreferencesRepository, parsePreferences } from "@/preferences/repository";
import { DEFAULT_LOOK, parseLook } from "@/preferences/look";
import { DEFAULT_PREFERENCES, type Preferences } from "@/preferences/types";
import { appRoutes } from "@/routes";
import "@/i18n";
import i18n from "@/i18n";

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(),
}));

import { invoke } from "@tauri-apps/api/core";

const PREFERENCES_KEY = "mylore.preferences";

function renderSettings() {
  const router = createMemoryRouter(appRoutes, { initialEntries: ["/settings"] });
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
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

beforeEach(() => {
  localStorage.clear();
  document.documentElement.removeAttribute("data-theme");
  document.documentElement.removeAttribute("dir");
  document.documentElement.removeAttribute("lang");
  document.documentElement.removeAttribute("data-density");
  vi.mocked(invoke).mockResolvedValue([]);
});

afterEach(async () => {
  vi.mocked(invoke).mockReset();
  await i18n.changeLanguage("en");
});

describe("preferences repository", () => {
  it("round-trips preferences through the localStorage backend", async () => {
    const repo = getPreferencesRepository();
    const input: Preferences = {
      theme: "dark",
      language: "ar",
      density: "compact",
      accent: "ocean",
      look: DEFAULT_LOOK,
    };
    await repo.save(input);
    await expect(repo.load()).resolves.toEqual(input);
    expect(JSON.parse(localStorage.getItem(PREFERENCES_KEY) ?? "{}")).toEqual(input);
  });

  it("resolves null when nothing is stored", async () => {
    const repo = getPreferencesRepository();
    await expect(repo.load()).resolves.toBeNull();
  });

  it("tolerates corrupt or partial storage", () => {
    expect(parsePreferences(null)).toBeNull();
    expect(parsePreferences("garbage")).toBeNull();
    expect(parsePreferences({})).toEqual(DEFAULT_PREFERENCES);
    expect(parsePreferences({ theme: "nope", accent: "nope" })).toEqual(DEFAULT_PREFERENCES);
    expect(parsePreferences({ theme: "nope" })).toEqual({
      theme: "system",
      language: "en",
      density: "comfortable",
      accent: "classic",
      look: DEFAULT_LOOK,
    });
    expect(parsePreferences({ theme: "dark", language: "fr" })).toEqual({
      theme: "dark",
      language: "en",
      density: "comfortable",
      accent: "classic",
      look: DEFAULT_LOOK,
    });
    expect(parsePreferences({ density: "tiny" })).toEqual({
      theme: "system",
      language: "en",
      density: "comfortable",
      accent: "classic",
      look: DEFAULT_LOOK,
    });
    expect(parsePreferences({ density: "compact" })).toEqual({
      theme: "system",
      language: "en",
      density: "compact",
      accent: "classic",
      look: DEFAULT_LOOK,
    });
  });
});

describe("settings page", () => {
  it("renders theme and language sections", async () => {
    renderSettings();
    expect(await screen.findByText("Theme")).toBeInTheDocument();
    expect(screen.getByText("Language")).toBeInTheDocument();
  });

  it("changes the theme and persists it to the preferences store", async () => {
    const user = userEvent.setup();
    renderSettings();
    const themeGroup = await within(screen.getByRole("main")).findByRole("group", {
      name: "Theme",
    });
    await user.click(within(themeGroup).getByRole("button", { name: "Dark" }));
    expect(document.documentElement.getAttribute("data-theme")).toBe("dark");
    expect(localStorage.getItem("mylore.theme")).toBe("dark");
    await waitFor(() => {
      expect(JSON.parse(localStorage.getItem(PREFERENCES_KEY) ?? "{}").theme).toBe("dark");
    });
  });

  it("changes the language with RTL and persists it", async () => {
    const user = userEvent.setup();
    renderSettings();
    const languageGroup = await within(screen.getByRole("main")).findByRole("group", {
      name: "Language",
    });
    await user.click(within(languageGroup).getByRole("button", { name: "ع" }));
    expect(document.documentElement.getAttribute("dir")).toBe("rtl");
    expect(document.documentElement.getAttribute("lang")).toBe("ar");
    await waitFor(() => {
      expect(JSON.parse(localStorage.getItem(PREFERENCES_KEY) ?? "{}").language).toBe("ar");
    });
  });

  it("offers every locale and switches to Turkish without RTL (MISSION-163)", async () => {
    const user = userEvent.setup();
    renderSettings();
    const languageGroup = await within(screen.getByRole("main")).findByRole("group", {
      name: "Language",
    });
    expect(
      within(languageGroup)
        .getAllByRole("button")
        .map((button) => button.textContent),
    ).toEqual(["EN", "ع", "TR", "ES"]);

    await user.click(within(languageGroup).getByRole("button", { name: "TR" }));
    expect(document.documentElement.getAttribute("lang")).toBe("tr");
    expect(document.documentElement.getAttribute("dir")).toBe("ltr");
    // The settings page re-renders in Turkish, so the section label is Turkish.
    expect(await screen.findByText("Dil")).toBeInTheDocument();
  });

  it("switches the density tier, reflects it on the root and persists it (MISSION-095)", async () => {
    const user = userEvent.setup();
    renderSettings();
    const densityGroup = await within(screen.getByRole("main")).findByRole("group", {
      name: "Density",
    });
    await user.click(within(densityGroup).getByRole("button", { name: "Compact" }));
    expect(document.documentElement.getAttribute("data-density")).toBe("compact");
    await waitFor(() => {
      expect(JSON.parse(localStorage.getItem(PREFERENCES_KEY) ?? "{}").density).toBe("compact");
    });

    await user.click(within(densityGroup).getByRole("button", { name: "Comfortable" }));
    expect(document.documentElement.getAttribute("data-density")).toBe("comfortable");
  });

  it("applies persisted preferences on mount", async () => {
    localStorage.setItem(
      PREFERENCES_KEY,
      JSON.stringify({
        theme: "dark",
        language: "ar",
        density: "compact",
        accent: "ocean",
        look: DEFAULT_LOOK,
      }),
    );
    renderSettings();
    await waitFor(() => {
      expect(document.documentElement.getAttribute("data-theme")).toBe("dark");
      expect(document.documentElement.getAttribute("dir")).toBe("rtl");
      expect(document.documentElement.getAttribute("data-density")).toBe("compact");
    });
    expect(await screen.findByRole("link", { name: "المكتبة" })).toBeInTheDocument();
  });
});

/* MISSION-158 — the theme and language switchers used to apply their change to
   the boot cache only (theme via `useTheme`, language via i18n's `setLanguage`),
   while startup loads the preferences store and overrides the cache. A choice
   made there was therefore reverted on the next launch. These tests pin
   the read/write round trip rather than the value on screen: the payload the
   repository writes (`mylore.preferences`, the same key `settings.json` holds)
   must carry every change, and it alone must be enough to restore a session. */
describe("preferences survive a restart (MISSION-158)", () => {
  const persisted = (): Record<string, unknown> =>
    JSON.parse(localStorage.getItem(PREFERENCES_KEY) ?? "{}");

  const group = (name: string) => screen.getByRole("group", { name });

  it("persists a picked theme, not only the boot cache", async () => {
    const user = userEvent.setup();
    renderSettings();

    await user.click(within(group("Theme")).getByRole("button", { name: "Dark" }));

    expect(document.documentElement.getAttribute("data-theme")).toBe("dark");
    expect(localStorage.getItem("mylore.theme")).toBe("dark");
    await waitFor(() => {
      expect(persisted().theme).toBe("dark");
    });
  });

  it("keeps an earlier choice when a later one is made", async () => {
    const user = userEvent.setup();
    renderSettings();

    await user.click(within(group("Theme")).getByRole("button", { name: "Dark" }));
    await user.click(within(group("Language")).getByRole("button", { name: "ع" }));

    expect(document.documentElement.getAttribute("data-theme")).toBe("dark");
    await waitFor(() => {
      expect(persisted()).toMatchObject({ theme: "dark", language: "ar" });
    });
  });

  it("restores choices from the stored payload alone", async () => {
    const user = userEvent.setup();
    const firstLaunch = renderSettings();

    await user.click(within(group("Theme")).getByRole("button", { name: "Dark" }));
    await user.click(within(group("Language")).getByRole("button", { name: "ع" }));
    await waitFor(() => {
      expect(persisted()).toMatchObject({ theme: "dark", language: "ar" });
    });
    firstLaunch.unmount();

    /* A relaunch: the boot cache is gone, so only the stored payload can bring
       the session back. This is what a user sees when the store was not written. */
    localStorage.removeItem("mylore.theme");
    localStorage.removeItem("mylore.lang");
    document.documentElement.removeAttribute("data-theme");
    document.documentElement.removeAttribute("dir");
    renderSettings();

    await waitFor(() => {
      expect(document.documentElement.getAttribute("data-theme")).toBe("dark");
      expect(document.documentElement.getAttribute("dir")).toBe("rtl");
    });
  });
});

describe("the stored look", () => {
  it("keeps what is valid and falls back for the rest", () => {
    expect(parseLook(undefined)).toEqual(DEFAULT_LOOK);
    expect(
      parseLook({ motion: "spin", depth: 900, art: "x", hue: 40, hiddenShelves: ["added", "?"] }),
    ).toEqual({ ...DEFAULT_LOOK, depth: 150, hue: 40, hiddenShelves: ["added"] });
  });
});
