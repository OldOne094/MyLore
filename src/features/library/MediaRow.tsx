import { Check } from "lucide-react";
import { Link } from "react-router";
import { useTranslation } from "react-i18next";
import { cn } from "@/lib/cn";
import type { AssetView } from "@/api";
import type { MediaListItem } from "./api";
import { CoverImage } from "./CoverImage";
import { FavoriteFlag } from "./FavoriteFlag";
import { NextUnitButton } from "./NextUnitButton";
import { progressText } from "./progress";

/* MISSION-040 — Library list rows. `dense` is the Compact tier (DESIGN_SYSTEM
   §8): smaller paddings, small text, no facts, smaller thumb. MISSION-062
   renders real cover art in the thumb when the parent passes a resolved `cover`
   view. MISSION-042 makes the row a link to the media detail page. MISSION-045
   adds bulk-select mode: when `selectable` the row becomes a toggle button with
   a leading checkbox. MISSION-049 overlays the next-unit control at the
   trailing edge. */

export interface MediaRowProps {
  item: MediaListItem;
  /** Resolved cover asset view for the thumb (MISSION-062). */
  cover?: AssetView | null;
  dense?: boolean;
  selectable?: boolean;
  selected?: boolean;
  onToggle?: (id: string) => void;
}

export function MediaRow({
  item,
  cover,
  dense = false,
  selectable = false,
  selected = false,
  onToggle,
}: MediaRowProps) {
  const { t } = useTranslation();
  const where = progressText(item.progress, t);

  const body = (
    <>
      <div
        className={cn(
          "flex shrink-0 items-center justify-center overflow-hidden rounded-[0.25rem] bg-bg-hover text-text-tertiary",
          dense ? "h-9 w-6" : "h-14 w-[2.35rem]",
        )}
      >
        <CoverImage
          asset={cover}
          contentType={item.content_type}
          alt={item.title}
          iconSize={dense ? 14 : 18}
        />
      </div>

      <div className="min-w-0 flex-1 text-start">
        <h3
          dir="auto"
          className={cn(
            "truncate font-semibold text-text-primary",
            dense ? "text-sm" : "text-base",
          )}
        >
          {item.title}
        </h3>
        {dense ? null : (
          <p className="flex gap-x-4 truncate text-sm text-text-secondary">
            <span>{t(`contentType.${item.content_type}`)}</span>
            {item.pub_status === "unknown" ? null : (
              <span>{t(`pubStatus.${item.pub_status}`)}</span>
            )}
            {item.release_year ? <span className="tabular-nums">{item.release_year}</span> : null}
          </p>
        )}
      </div>

      {item.favorite && <FavoriteFlag />}
      {where ? (
        <span className="shrink-0 text-sm tabular-nums text-text-secondary">{where}</span>
      ) : null}
    </>
  );

  const rowClasses = cn(
    "flex w-full items-center gap-3 rounded-md transition-colors duration-150 ease-out hover:bg-text-primary/8 focus-visible:outline-offset-0",
    dense ? "px-2 py-0.5" : "px-3 py-1.5",
  );

  if (selectable) {
    return (
      <button
        type="button"
        aria-pressed={selected}
        aria-label={item.title}
        onClick={() => onToggle?.(item.id)}
        className={cn(rowClasses, selected && "bg-text-primary/12")}
      >
        <span
          aria-hidden="true"
          className={cn(
            "flex size-5 shrink-0 items-center justify-center rounded-sm border",
            selected
              ? "border-accent bg-accent text-bg-base"
              : "border-border-strong bg-bg-surface",
          )}
        >
          {selected && <Check size={13} />}
        </span>
        {body}
      </button>
    );
  }

  return (
    <div className="relative">
      <Link
        to={`/library/${item.id}`}
        aria-label={item.title}
        data-media-id={item.id}
        className={cn(rowClasses, item.progress.next_label && (dense ? "pe-11" : "pe-32"))}
      >
        {body}
      </Link>
      <NextUnitButton item={item} dense={dense} quiet className="end-3 top-1/2 -translate-y-1/2" />
    </div>
  );
}
