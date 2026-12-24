import type { CSSProperties } from "react";
import { NavLink } from "react-router";
import type { AssetView } from "@/api";
import { cn } from "@/lib/cn";
import { clothHue } from "@/themes/room";
import type { MediaListItem } from "./api";
import { CoverImage } from "./CoverImage";
import { FavoriteFlag } from "./FavoriteFlag";
import { ProgressBar } from "./ProgressBar";

/* One cover. On a shelf without captions (`named`), a title that has no art
   gets its name set on the room colour instead of an anonymous box, and one
   that has art says its name when pointed at. */

export function PosterArt({
  item,
  cover,
  named = false,
}: {
  item: MediaListItem;
  cover?: AssetView | null;
  named?: boolean;
}) {
  const cached = cover?.status === "cached" && Boolean(cover.local_path);
  // Not while the art is still being looked up: the colour would flash first.
  const plain = !item.cover_asset_id || (cover != null && !cached);
  return (
    <>
      {plain ? (
        <span className="cloth" style={{ "--cloth": clothHue(item.title) } as CSSProperties} />
      ) : null}
      <CoverImage
        asset={cover}
        contentType={item.content_type}
        alt={item.title}
        iconSize={26}
        className={cn(
          named ? "absolute inset-x-0 bottom-6" : "relative h-full w-full",
          plain && "text-white/70",
        )}
      />
      {named ? (
        <span
          aria-hidden="true"
          dir="auto"
          className={cn(
            "absolute inset-x-0 text-start font-title font-bold leading-snug",
            cached
              ? "poster-name bottom-0 px-3 pb-5 pt-12 text-base text-white"
              : "top-0 line-clamp-5 p-3 text-md text-text-primary [.cloth~&]:text-white",
          )}
        >
          {item.title}
        </span>
      ) : null}
      {item.favorite ? (
        <FavoriteFlag
          size={13}
          className="absolute start-2 bottom-3 size-6 rounded-full bg-bg-base/90"
        />
      ) : null}
      <ProgressBar
        percent={item.progress.percent}
        className="poster-progress absolute inset-x-2 bottom-2"
      />
    </>
  );
}

export function PosterLink({
  item,
  cover,
  named,
  lit = false,
  morph = true,
}: {
  item: MediaListItem;
  cover?: AssetView | null;
  named?: boolean;
  /** The title the page is currently showing. */
  lit?: boolean;
  /** False where the page shows the title's volume already. */
  morph?: boolean;
}) {
  return (
    <NavLink
      to={`/library/${item.id}`}
      viewTransition
      // The cover turns into the volume on the title's page, and back.
      style={({ isTransitioning }) =>
        morph && isTransitioning ? { viewTransitionName: "book" } : undefined
      }
      aria-label={item.title}
      data-media-id={item.id}
      data-lit={lit}
      className="poster"
    >
      <PosterArt item={item} cover={cover} named={named} />
    </NavLink>
  );
}
