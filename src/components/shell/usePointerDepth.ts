import { useEffect } from "react";
import { motionAllowed } from "@/preferences/look";

/* Things lean towards the pointer. Elements marked `data-tilt` follow it across
   the whole window (--px/--py, -1…1); the cover under it follows it across the
   cover (--tx/--ty). CSS turns the numbers into movement. */

function centred(value: number, start: number, size: number): string {
  return (((value - start) / size) * 2 - 1).toFixed(3);
}

export function usePointerDepth() {
  useEffect(() => {
    let frame = 0;
    let last: PointerEvent | null = null;
    const update = () => {
      frame = 0;
      if (!last || !motionAllowed()) return;
      const { clientX, clientY, target } = last;
      document.querySelectorAll<HTMLElement>("[data-tilt]").forEach((element) => {
        element.style.setProperty("--px", centred(clientX, 0, window.innerWidth));
        element.style.setProperty("--py", centred(clientY, 0, window.innerHeight));
      });
      const poster = (target as Element | null)?.closest?.<HTMLElement>(".poster");
      if (!poster) return;
      const box = poster.getBoundingClientRect();
      poster.style.setProperty("--tx", centred(clientX, box.left, box.width));
      poster.style.setProperty("--ty", centred(clientY, box.top, box.height));
    };
    const onMove = (event: PointerEvent) => {
      if (event.pointerType === "touch") return;
      last = event;
      frame ||= requestAnimationFrame(update);
    };
    window.addEventListener("pointermove", onMove, { passive: true });
    return () => {
      window.removeEventListener("pointermove", onMove);
      cancelAnimationFrame(frame);
    };
  }, []);
}
