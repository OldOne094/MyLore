import { Check } from "lucide-react";
import { useTranslation } from "react-i18next";
import { cn } from "@/lib/cn";
import type { AssetView } from "@/api";
import type { MediaListItem } from "./api";
import { NextUnitButton } from "./NextUnitButton";
import { PosterArt, PosterLink } from "./Poster";

/* MISSION-040 — Single library card in the wall: the cover, then the title and
   two facts under it. MISSION-062 renders real cover art through the asset
   pipeline when the parent passes a resolved `cover` view. MISSION-042 makes it
   a link to the detail page. MISSION-045 adds bulk-select mode: when
   `selectable` the card becomes a toggle button (aria-pressed) with a corner
   checkbox. MISSION-049 overlays the next-unit pill, shown on hover or focus. */

export interface MediaCardProps {
  item: MediaListItem;
  /** Resolved cover asset view for the poster (MISSION-062). */
  cover?: AssetView | null;
  /** The title the page is currently showing. */
  lit?: boolean;
  /** The cover alone, for views that name it elsewhere. */
  bare?: boolean;
  selectable?: boolean;
  selected?: boolean;
  onToggle?: (id: string) => void;
}

export function MediaCard({
  item,
  cover,
  lit = false,
  bare = false,
  selectable = false,
  selected = false,
  onToggle,
}: MediaCardProps) {
  const { t } = useTranslation();

  const caption = bare ? null : (
    <span className="mt-2 block px-0.5 text-start">
      <h3 dir="auto" className="truncate text-sm font-semibold text-text-primary">
        {item.title}
      </h3>
      <span className="flex gap-x-3 truncate text-xs text-text-secondary">
        <span>{t(`contentType.${item.content_type}`)}</span>
        {item.pub_status === "unknown" ? null : <span>{t(`pubStatus.${item.pub_status}`)}</span>}
      </span>
    </span>
  );

  if (selectable) {
    return (
      <button
        type="button"
        aria-pressed={selected}
        aria-label={item.title}
        data-media-id={item.id}
        onClick={() => onToggle?.(item.id)}
        className="block w-full"
      >
        <span className="poster" data-lit={selected}>
          <PosterArt item={item} cover={cover} named={bare} />
          <span
            aria-hidden="true"
            className={cn(
              "absolute end-2 top-2 z-10 flex size-6 items-center justify-center rounded-sm border",
              selected
                ? "border-accent bg-accent text-bg-base"
                : "border-border-strong bg-bg-surface",
            )}
          >
            {selected && <Check size={15} />}
          </span>
        </span>
        {caption}
      </button>
    );
  }

  return (
    <div className="group relative">
      <PosterLink item={item} cover={cover} lit={lit} named={bare} />
      {caption}
      {bare ? null : (
        <NextUnitButton
          item={item}
          className="end-2 top-2 opacity-0 focus-visible:opacity-100 group-focus-within:opacity-100 group-hover:opacity-100"
        />
      )}
    </div>
  );
}
