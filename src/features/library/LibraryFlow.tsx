import { useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { useVirtualizer } from "@tanstack/react-virtual";
import { motionAllowed } from "@/preferences/look";
import { useAssetViews, useMediaDetailQuery, type MediaListItem } from "./api";
import { buildLibraryRows, type LibraryGroupBy } from "./grouping";
import { MediaCard } from "./MediaCard";
import { LogNextButton, MediaSummary } from "./MediaSummary";
import { useRoomArt, useSpotlight } from "./spotlight";

/* The library as covers standing in space: the one in the middle faces the
   user, the others turn away. Each slot is told how many
   places it is from the middle (--at) and CSS turns it (`.flow-cover`), so the
   movement never waits for React. Windowed like the other views. */

/** The strip holds the cover and its reflection. */
const REFLECTION = 1.2;
const SETTLED_MS = 90;
/** Wheel travel that counts as one step; touchpads send it in small pieces. */
const WHEEL_STEP = 60;

/** Where the user left the shelf, to return there from a title's page. */
let last = { key: "", index: 0 };

export function LibraryFlow({
  items,
  groupBy,
  scrollKey,
  coverScale,
  selectable,
  selected,
  onToggle,
}: {
  items: MediaListItem[];
  groupBy: LibraryGroupBy;
  scrollKey: string;
  coverScale: number;
  selectable: boolean;
  selected: ReadonlySet<string>;
  onToggle: (id: string) => void;
}) {
  const { t, i18n } = useTranslation();
  const scroller = useRef<HTMLDivElement>(null);
  const [box, setBox] = useState({ width: 1200, height: 360 });
  useLayoutEffect(() => {
    const element = scroller.current;
    if (!element) return;
    const update = () => {
      if (element.clientHeight > 0) {
        setBox({ width: element.clientWidth, height: element.clientHeight });
      }
    };
    update();
    const observer = new ResizeObserver(update);
    observer.observe(element);
    return () => observer.disconnect();
  }, []);

  const height = ((box.height - 40) / REFLECTION) * Math.min(1, coverScale);
  const cover = Math.round((height * 2) / 3);
  const step = Math.round(cover * 0.84);
  const rows = useMemo(
    () =>
      buildLibraryRows(items, groupBy, 1, (group, raw) => {
        if (raw === "unknown" && group === "year") return t("library.groupUnknown");
        if (group === "content_type") return t(`contentType.${raw}`);
        return group === "pub_status" ? t(`pubStatus.${raw}`) : raw;
      }),
    [items, groupBy, t],
  );

  const start = last.key === scrollKey ? Math.min(last.index, rows.length - 1) : 0;
  const index = useRef(start);
  // eslint-disable-next-line react-hooks/incompatible-library -- as in VirtualizedLibrary.
  const virtualizer = useVirtualizer({
    horizontal: true,
    isRtl: i18n.dir() === "rtl",
    count: rows.length,
    getScrollElement: () => scroller.current,
    estimateSize: () => step,
    paddingStart: (box.width - step) / 2,
    paddingEnd: (box.width - step) / 2,
    overscan: 5,
    initialOffset: start * step,
  });

  // By hand: the virtualizer's own scrolling ignores right-to-left.
  const scrollTo = (place: number, behavior: ScrollBehavior = "auto") => {
    index.current = Math.min(rows.length - 1, Math.max(0, place));
    const left = index.current * step * (i18n.dir() === "rtl" ? -1 : 1);
    scroller.current?.scrollTo?.({ left, behavior });
  };
  const turnCovers = () => {
    const middle = Math.abs(scroller.current?.scrollLeft ?? 0) / step;
    scroller.current?.querySelectorAll<HTMLElement>("[data-place]").forEach((slot) => {
      slot.style.setProperty("--at", (Number(slot.dataset.place) - middle).toFixed(3));
    });
  };

  // The sizes follow the window: keep the same title in the middle.
  useLayoutEffect(() => {
    virtualizer.measure();
    scrollTo(index.current);
    // eslint-disable-next-line react-hooks/exhaustive-deps -- only a new size moves it.
  }, [virtualizer, step, box.width]);
  useLayoutEffect(turnCovers); // slots come and go as the strip moves

  const shownKey = useRef(scrollKey);
  useEffect(() => {
    if (shownKey.current === scrollKey) return;
    shownKey.current = scrollKey;
    scrollTo(0);
    // eslint-disable-next-line react-hooks/exhaustive-deps -- only a new list resets it.
  }, [scrollKey]);

  const { lit, light, bind } = useSpotlight(items, false);
  const settle = useRef<number | undefined>(undefined);
  useEffect(() => () => window.clearTimeout(settle.current), []);
  const lightMiddle = () => {
    index.current = Math.min(
      rows.length - 1,
      Math.max(0, Math.round(Math.abs(scroller.current?.scrollLeft ?? 0) / step)),
    );
    last = { key: scrollKey, index: index.current };
    const row = rows[index.current];
    if (row?.kind === "items") light(row.items[0].id);
  };
  useLayoutEffect(() => {
    const row = rows[start];
    if (row?.kind === "items") light(row.items[0].id);
    // Only where the shelf opens; scrolling takes over from there.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  const goTo = (next: number) => scrollTo(next, motionAllowed() ? "smooth" : "auto");
  const wheel = useRef(0);

  const { data: detail } = useMediaDetailQuery(lit?.id ?? "");
  useRoomArt(lit ? detail : null, true);

  const visible = virtualizer.getVirtualItems();
  const coverIds = visible.flatMap((virtual) => {
    const row = rows[virtual.index];
    return row?.kind === "items" ? (row.items[0].cover_asset_id ?? []) : [];
  });
  const { data: assets } = useAssetViews(coverIds);
  // Keeps covers on screen while the next batch resolves, and has the lit one
  // ready for the title page to open with.
  useAssetViews(lit?.cover_asset_id ? [lit.cover_asset_id] : []);
  const known = useRef(new Map<string, NonNullable<typeof assets>[number]>());
  for (const asset of assets ?? []) known.current.set(asset.id, asset);

  return (
    <div className="flex min-h-0 flex-1 flex-col">
      <div
        ref={scroller}
        role="list"
        aria-label={t("nav.library")}
        data-library-scroll
        data-flow
        {...bind}
        onScroll={() => {
          turnCovers();
          window.clearTimeout(settle.current);
          settle.current = window.setTimeout(lightMiddle, SETTLED_MS);
        }}
        onWheel={(event) => {
          if (event.deltaX !== 0) return; // already sideways
          wheel.current += event.deltaY;
          if (Math.abs(wheel.current) < WHEEL_STEP) return;
          goTo(index.current + Math.sign(wheel.current));
          wheel.current = 0;
        }}
        className="flow no-scrollbar min-h-0 flex-1"
      >
        <div className="relative h-full" style={{ width: virtualizer.getTotalSize() }}>
          {visible.map((virtual) => {
            const row = rows[virtual.index];
            if (!row) return null;
            const item = row.kind === "items" ? row.items[0] : null;
            return (
              <div
                key={row.key}
                role="listitem"
                data-place={virtual.index}
                data-lit={item !== null && item.id === lit?.id}
                className="flow-slot"
                style={{ insetInlineStart: virtual.start, width: step }}
                onFocus={(event) => {
                  if (event.target.matches(":focus-visible")) goTo(virtual.index);
                }}
              >
                <div className="flow-cover" style={{ width: cover }}>
                  {item ? (
                    <MediaCard
                      bare
                      item={item}
                      cover={known.current.get(item.cover_asset_id ?? "")}
                      selectable={selectable}
                      selected={selected.has(item.id)}
                      onToggle={onToggle}
                    />
                  ) : (
                    <span className="flex aspect-[2/3] items-center justify-center text-center font-title text-xl font-extrabold">
                      {row.kind === "header" ? row.label : null}
                    </span>
                  )}
                </div>
              </div>
            );
          })}
        </div>
      </div>
      {lit ? (
        // A fixed height: the covers above must not resize from title to title.
        <section
          aria-label={t("dashboard.focused")}
          className="relative flex h-[clamp(9.5rem,24vh,13rem)] shrink-0 justify-center px-gutter pb-5 text-center"
        >
          <div key={lit.id} className="reveal flex w-full max-w-4xl flex-col items-center gap-2">
            <MediaSummary item={lit} brief>
              {selectable ? null : <LogNextButton item={lit} />}
            </MediaSummary>
          </div>
        </section>
      ) : null}
    </div>
  );
}
