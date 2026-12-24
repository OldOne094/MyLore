import { useEffect } from "react";
import { isTypingTarget } from "./useShortcuts";

/* Arrow keys move between controls by where they are on screen, so the whole
   app can be driven from the couch. Widgets with arrow keys of their own (tabs,
   trees, menus, text fields) keep them. */

export type Direction = "up" | "down" | "left" | "right";
type Box = Pick<DOMRect, "left" | "right" | "top" | "bottom">;

const KEYS: Record<string, Direction> = {
  ArrowUp: "up",
  ArrowDown: "down",
  ArrowLeft: "left",
  ArrowRight: "right",
};

/** Index of the nearest box in `direction`, or -1. Sideways moves stay on the
    same line; vertical ones prefer what is straight ahead. */
export function nearestInDirection(from: Box, boxes: Box[], direction: Direction): number {
  const sideways = direction === "left" || direction === "right";
  const sign = direction === "left" || direction === "up" ? -1 : 1;
  const middle = (box: Box, horizontal: boolean) =>
    horizontal ? (box.left + box.right) / 2 : (box.top + box.bottom) / 2;

  let best = -1;
  let bestScore = Infinity;
  boxes.forEach((box, index) => {
    const along = (middle(box, sideways) - middle(from, sideways)) * sign;
    if (along < 6) return;
    const overlap = sideways
      ? Math.min(from.bottom, box.bottom) - Math.max(from.top, box.top)
      : Math.min(from.right, box.right) - Math.max(from.left, box.left);
    if (sideways && overlap <= 0) return;
    const aside = overlap > 0 ? 0 : Math.abs(middle(box, !sideways) - middle(from, !sideways));
    const score = along + aside * 2;
    if (score < bestScore) {
      best = index;
      bestScore = score;
    }
  });
  return best;
}

const FOCUSABLE =
  "a[href], button:not(:disabled), input:not(:disabled), select:not(:disabled), [tabindex='0']";
const OWN_ARROWS =
  "[role='dialog'], [role='menu'], [role='listbox'], [role='tree'], [role='tablist'], select";

function moveFocus(event: KeyboardEvent) {
  const direction = KEYS[event.key];
  if (!direction || event.defaultPrevented) return;
  if (event.ctrlKey || event.metaKey || event.altKey || event.shiftKey) return;
  if (isTypingTarget(event.target)) return;
  // A dialog keeps its own keys, unless it is made of links like a page is.
  const dialog = document.querySelector("[role='dialog'][data-state='open']");
  if (dialog && !dialog.hasAttribute("data-arrows")) return;

  const current = document.activeElement;
  let next: HTMLElement | null | undefined;
  if (!current || current === document.body || current.id === "main-content") {
    // Nothing chosen yet: start on the first title, if this page has any.
    next = document.querySelector<HTMLElement>("main [data-media-id]");
  } else {
    if (!dialog && current.closest(OWN_ARROWS)) return;
    const candidates = [...(dialog ?? document).querySelectorAll<HTMLElement>(FOCUSABLE)].filter(
      (element) => element !== current && element.tabIndex >= 0 && element.offsetParent !== null,
    );
    const boxes = candidates.map((element) => element.getBoundingClientRect());
    next = candidates[nearestInDirection(current.getBoundingClientRect(), boxes, direction)];
  }
  if (!next) return; // let the page scroll
  event.preventDefault();
  next.focus({ preventScroll: true });
  if (next.closest("[data-flow]")) return; // it brings the title to the middle itself
  next.scrollIntoView({
    block: "nearest",
    inline: "nearest",
    behavior: matchMedia("(prefers-reduced-motion: reduce)").matches ? "auto" : "smooth",
  });
}

export function useSpatialNavigation() {
  useEffect(() => {
    window.addEventListener("keydown", moveFocus);
    return () => window.removeEventListener("keydown", moveFocus);
  }, []);
}
