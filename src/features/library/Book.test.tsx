import { afterEach, describe, expect, it, vi } from "vitest";
import { render } from "@testing-library/react";
import "@/i18n";
import { Book } from "./Book";

vi.mock("@tauri-apps/api/core", () => ({ convertFileSrc: (path: string) => path }));

const progress = (completed: number) => ({
  completed,
  total: 40,
  percent: null,
  next_label: null,
  next_node_id: null,
});
const book = (completed?: number) => (
  <Book
    title="Sword"
    contentType="novel"
    progress={completed === undefined ? undefined : progress(completed)}
  />
);

describe("Book", () => {
  const animate = vi.fn();
  Element.prototype.animate = animate;
  afterEach(() => {
    animate.mockClear();
    delete document.documentElement.dataset.motion;
  });

  it("opens when a chapter is logged, not when progress loads or is undone", () => {
    const { rerender } = render(book());
    rerender(book(12));
    expect(animate).not.toHaveBeenCalled();

    rerender(book(13));
    expect(animate).toHaveBeenCalledTimes(2); // the board and a page
    rerender(book(12));
    expect(animate).toHaveBeenCalledTimes(2);
  });

  it("stays shut with motion off", () => {
    document.documentElement.dataset.motion = "off";
    const { rerender } = render(book(12));
    rerender(book(13));
    expect(animate).not.toHaveBeenCalled();
  });
});
