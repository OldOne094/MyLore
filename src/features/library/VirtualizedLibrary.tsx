import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { useVirtualizer } from "@tanstack/react-virtual";
import type { Virtualizer } from "@tanstack/react-virtual";
import { cn } from "@/lib/cn";
import type { AssetView } from "@/api";
import type { MediaListItem } from "./api";
import { useAssetViews, useMediaDetailQuery } from "./api";
import { MediaCard } from "./MediaCard";
import { MediaRow } from "./MediaRow";
import { MediaFacts, MediaProgress } from "./MediaSummary";
import { PosterArt } from "./Poster";
import { useRoomArt, useSpotlight } from "./spotlight";
import type { LibraryView } from "./LibraryViewSwitcher";
import { buildLibraryRows, type LibraryGroupBy, type LibraryRow } from "./grouping";

/* MISSION-040/041 — Virtualized library rendering. Grid (2:3 poster cards), List (comfortable rows), Compact (dense rows). Every view
   windows through @tanstack/react-virtual against the local scroll container,
   so 10,000+ entries render without jank (REQ-PERF library line). MISSION-041
   adds group-by: the flat row model interleaves group-header rows with item
   rows, all virtualized together. MISSION-062 batch-resolves the covers of the
   *currently visible* window through `useAssetViews` so scrolling fetches covers
   lazily, one batch per visible page. */

/** Room one cover needs, gap included, before the wall gains a column. */
const COLUMN_WIDTH = 172;
const HEADER_SIZE = 40;

function useGridWidth(scrollRef: React.RefObject<HTMLDivElement | null>): number {
  const [width, setWidth] = useState(window.innerWidth);

  useLayoutEffect(() => {
    const element = scrollRef.current;
    if (!element) return;
    const update = () => setWidth(element.clientWidth);
    update();
    const observer = new ResizeObserver(update);
    observer.observe(element);
    return () => observer.disconnect();
  }, [scrollRef]);

  return width;
}

/** Where the user left the library, to return there from a title's page. */
let lastScroll = { key: "", offset: 0 };

export interface VirtualizedLibraryProps {
  view: Exclude<LibraryView, "shelf">;
  items: MediaListItem[];
  groupBy?: LibraryGroupBy;
  /** Identifies this arrangement of the shelf; its scroll position is kept. */
  scrollKey: string;
  /** Bulk-select mode: cards/rows render as toggles instead of links (MISSION-045). */
  selectable?: boolean;
  selected?: ReadonlySet<string>;
  onToggle?: (id: string) => void;
  className?: string;
}

export function VirtualizedLibrary({
  view,
  items,
  groupBy = "none",
  scrollKey,
  selectable = false,
  selected,
  onToggle,
  className,
}: VirtualizedLibraryProps) {
  const { t } = useTranslation();
  const scrollRef = useRef<HTMLDivElement>(null);
  const width = useGridWidth(scrollRef);
  const columns = Math.max(2, Math.floor(width / COLUMN_WIDTH));

  // Two-by-three covers plus the caption; close enough that restoring a scroll
  // position lands on the same row before the rows are measured.
  const rowSize = view === "grid" ? (width / columns) * 1.4 + 72 : view === "compact" ? 42 : 72;

  const rows: LibraryRow[] = useMemo(() => {
    const labelFor = (group: LibraryGroupBy, raw: string): string => {
      if (group === "year" && raw === "unknown") return t("library.groupUnknown");
      if (group === "content_type") return t(`contentType.${raw}`);
      if (group === "pub_status") return t(`pubStatus.${raw}`);
      return raw;
    };
    const itemColumns = view === "grid" ? columns : 1;
    return buildLibraryRows(items, groupBy, itemColumns, labelFor);
  }, [items, groupBy, view, columns, t]);

  const rowsRef = useRef(rows);
  rowsRef.current = rows;

  /* MISSION-062 — track the visible window so covers batch-resolve lazily.
     `onChange` fires on every virtualizer range/scroll change; we read the
     currently rendered rows and collect their cover asset ids into state, which
     drives `useAssetViews` (deduped, one batch per visible page). */
  const virtualizerRef = useRef<Virtualizer<HTMLDivElement, Element> | null>(null);
  const [visibleAssetIds, setVisibleAssetIds] = useState<string[]>([]);
  const updateVisibleAssets = useCallback(() => {
    const ids = new Set<string>();
    for (const virtual of virtualizerRef.current!.getVirtualItems()) {
      const entry = rowsRef.current[virtual.index];
      if (!entry || entry.kind === "header") continue;
      for (const item of entry.items) {
        if (item.cover_asset_id) ids.add(item.cover_asset_id);
      }
    }
    setVisibleAssetIds((previous) => {
      const same = previous.length === ids.size && previous.every((id) => ids.has(id));
      return same ? previous : [...ids];
    });
  }, []);

  // eslint-disable-next-line react-hooks/incompatible-library -- TanStack Virtual is inherently non-memoizable; compiler skipping it is expected.
  const virtualizer = useVirtualizer({
    count: rows.length,
    getScrollElement: () => scrollRef.current,
    estimateSize: (index) => (rowsRef.current[index]?.kind === "header" ? HEADER_SIZE : rowSize),
    overscan: view === "grid" ? 2 : 8,
    initialOffset: lastScroll.key === scrollKey ? lastScroll.offset : 0,
    onChange: updateVisibleAssets,
  });
  virtualizerRef.current = virtualizer;

  // Another filter, sort or view starts from the top.
  const shownKey = useRef(scrollKey);
  useEffect(() => {
    if (shownKey.current === scrollKey) return;
    shownKey.current = scrollKey;
    virtualizerRef.current?.scrollToOffset(0);
  }, [scrollKey]);

  const { lit, bind } = useSpotlight(items, view !== "grid");
  const { data: detail } = useMediaDetailQuery(lit?.id ?? "");
  useRoomArt(lit ? detail : null, false);
  const { data: litCovers } = useAssetViews(lit?.cover_asset_id ? [lit.cover_asset_id] : []);

  const { data: assetViews } = useAssetViews(visibleAssetIds);
  const coverById = useMemo(() => {
    const map = new Map<string, AssetView>();
    for (const view of assetViews ?? []) map.set(view.id, view);
    return map;
  }, [assetViews]);

  return (
    <div className={cn("flex min-h-0 flex-1", className)}>
      <div
        ref={scrollRef}
        role="list"
        aria-label={t("nav.library")}
        data-library-scroll
        {...bind}
        onScroll={(event) => {
          lastScroll = { key: scrollKey, offset: event.currentTarget.scrollTop };
        }}
        className="min-h-0 min-w-0 flex-1 overflow-auto"
      >
        <div className="relative w-full" style={{ height: virtualizer.getTotalSize() }}>
          {virtualizer.getVirtualItems().map((row) => {
            const entry = rows[row.index];
            if (entry.kind === "header") {
              return (
                <div
                  key={entry.key}
                  ref={virtualizer.measureElement}
                  data-index={row.index}
                  className="absolute inset-x-0 top-0 flex items-end px-gutter pb-1"
                  style={{ height: HEADER_SIZE, transform: `translateY(${row.start}px)` }}
                >
                  <span className="font-title text-base font-bold text-text-primary">
                    {entry.label}
                  </span>
                </div>
              );
            }

            if (view === "grid") {
              return (
                <div
                  key={entry.key}
                  ref={virtualizer.measureElement}
                  data-index={row.index}
                  className="absolute inset-x-0 top-0 grid gap-5 px-gutter pb-3 pt-3"
                  style={{
                    gridTemplateColumns: `repeat(${columns}, minmax(0, 1fr))`,
                    transform: `translateY(${row.start}px)`,
                  }}
                >
                  {entry.items.map((item) => (
                    <MediaCard
                      key={item.id}
                      item={item}
                      cover={item.cover_asset_id ? coverById.get(item.cover_asset_id) : null}
                      selectable={selectable}
                      selected={selected?.has(item.id) ?? false}
                      onToggle={onToggle}
                    />
                  ))}
                </div>
              );
            }

            const item = entry.items[0];
            if (!item) return null;
            return (
              <div
                key={entry.key}
                ref={virtualizer.measureElement}
                data-index={row.index}
                className="absolute inset-x-0 top-0 px-[calc(var(--gutter)-0.75rem)] pb-1"
                style={{ transform: `translateY(${row.start}px)` }}
              >
                <MediaRow
                  item={item}
                  cover={item.cover_asset_id ? coverById.get(item.cover_asset_id) : null}
                  dense={view === "compact"}
                  selectable={selectable}
                  selected={selected?.has(item.id) ?? false}
                  onToggle={onToggle}
                />
              </div>
            );
          })}
        </div>
      </div>
      {view === "list" && lit && !selectable ? (
        <aside
          aria-label={t("dashboard.focused")}
          className="hidden w-[38%] shrink-0 flex-col items-start gap-3 overflow-y-auto px-gutter pb-6 pt-1 lg:flex"
        >
          <div className="poster w-[min(13rem,60%)] shrink-0">
            <PosterArt item={lit} cover={litCovers?.[0]} />
          </div>
          <h2 dir="auto" className="line-clamp-3 text-xl font-extrabold leading-snug">
            {lit.title}
          </h2>
          <MediaFacts item={lit} />
          <MediaProgress progress={lit.progress} />
          {detail?.synopsis ? (
            <p dir="auto" className="line-clamp-6 text-pretty text-text-primary">
              {detail.synopsis}
            </p>
          ) : null}
        </aside>
      ) : null}
    </div>
  );
}
