import { afterEach, describe, expect, it, vi } from "vitest";
import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { ToastProvider } from "@/components/ui";
import "@/i18n";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));

import { invoke } from "@tauri-apps/api/core";
import { lastDays } from "./days";
import { ReadingLogSync } from "./ReadingLogSync";

const QUIET = { added: [], updated: [], questions: [], failed: [] };
const QUESTION = {
  source_id: "s-1",
  title: "Sword of Dawn",
  candidate: { media_id: "m-1", title: "The Sword of Dawn" },
};

function renderSync(sync: () => Promise<unknown>) {
  vi.mocked(invoke).mockImplementation((cmd: string) =>
    cmd === "reading_log_sync" ? sync() : Promise.resolve(null),
  );
  render(
    <QueryClientProvider client={new QueryClient()}>
      <ToastProvider>
        <ReadingLogSync />
      </ToastProvider>
    </QueryClientProvider>,
  );
}

const syncs = () =>
  vi.mocked(invoke).mock.calls.filter(([cmd]) => cmd === "reading_log_sync").length;

afterEach(() => {
  vi.mocked(invoke).mockReset();
});

describe("lastDays", () => {
  it("fills days without reading, across a month boundary", () => {
    const days = lastDays(
      [
        { date: "2026-03-01", seconds: 60 },
        { date: "2026-02-27", seconds: 30 },
        { date: "2026-01-01", seconds: 999 },
      ] as Parameters<typeof lastDays>[0],
      3,
      new Date(2026, 2, 1, 0, 30),
    );
    expect(days).toEqual([
      { date: "2026-02-27", seconds: 30 },
      { date: "2026-02-28", seconds: 0 },
      { date: "2026-03-01", seconds: 60 },
    ]);
  });
});

describe("ReadingLogSync", () => {
  it("announces news and does not sync again on a quick return to the window", async () => {
    renderSync(() => Promise.resolve({ ...QUIET, added: ["a"] }));
    expect(await screen.findByText("1 title added")).toBeInTheDocument();
    fireEvent.focus(window);
    expect(syncs()).toBe(1);
  });

  it("asks about a look-alike title and sends the answer", async () => {
    let answered = false;
    renderSync(() => Promise.resolve(answered ? QUIET : { ...QUIET, questions: [QUESTION] }));
    const [same] = (await screen.findByRole("dialog")).querySelectorAll("button");
    answered = true;
    await userEvent.click(same);
    expect(invoke).toHaveBeenCalledWith("reading_log_resolve", {
      sourceId: "s-1",
      mediaId: "m-1",
    });
    await waitFor(() => expect(screen.queryByRole("dialog")).not.toBeInTheDocument());
  });
});
