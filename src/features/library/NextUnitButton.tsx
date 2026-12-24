import { Play } from "lucide-react";
import { cn } from "@/lib/cn";
import type { MediaListItem } from "./api";
import { useMarkNext } from "./progress";

/* MISSION-049 — In-grid quick control. A pill on the card's poster (icon-only
   on the dense list row) that marks the next unit done in one click. It must
   render as a sibling of the card/row `<Link>` — an interactive element nested
   inside a link is invalid — so it sits absolutely positioned above the link.
   Hidden when there is nothing left to mark or in select mode. */

export function NextUnitButton({
  item,
  dense = false,
  quiet = false,
  className,
}: {
  item: MediaListItem;
  dense?: boolean;
  /** In a list, where one per row in full colour would shout. */
  quiet?: boolean;
  className?: string;
}) {
  const next = useMarkNext(item);
  if (!next.label) return null;

  return (
    <button
      type="button"
      onClick={next.run}
      disabled={next.isPending}
      aria-label={next.label}
      title={next.label}
      className={cn(
        "absolute z-10 inline-flex items-center justify-center gap-1 rounded-full transition-[background-color,scale,opacity] duration-150 ease-out active:scale-[0.96] disabled:pointer-events-none disabled:opacity-60",
        quiet
          ? "bg-text-primary/10 text-text-primary hover:bg-accent hover:text-bg-base"
          : "bg-accent text-bg-base shadow-sm hover:bg-accent-hover",
        dense ? "size-6" : "h-7 px-2.5",
        className,
      )}
    >
      <Play size={11} aria-hidden="true" className="rtl:rotate-180" />
      {dense ? null : <span className="text-xs font-semibold leading-none">{next.unit}</span>}
    </button>
  );
}
