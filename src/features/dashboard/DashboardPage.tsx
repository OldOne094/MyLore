import { LayoutDashboard, Library, Plus, RefreshCcw, Upload, Zap } from "lucide-react";
import { useMemo } from "react";
import { useTranslation } from "react-i18next";
import { Link } from "react-router";
import type { AssetView } from "@/api";
import { Button, EmptyState, Skeleton } from "@/components/ui";
import { ImportFileDialog } from "@/features/import/ImportFileDialog";
import { AddMediaDialog } from "@/features/library/AddMediaDialog";
import { Book } from "@/features/library/Book";
import { unitLabel } from "@/features/library/progress";
import { useLook } from "@/preferences/usePreferences";
import { useAssetViews, useMediaDetailQuery } from "@/features/library/api";
import { LogNextButton, MediaSummary } from "@/features/library/MediaSummary";
import { PosterLink } from "@/features/library/Poster";
import { useRoomArt, useSpotlight } from "@/features/library/spotlight";
import { useDashboardSummaryQuery, type MediaListItem } from "./api";

/* Home (MISSION-050, REQ-DASH-001). A stage for the title being looked at, over
   shelves of covers: continue, recently added, recently completed. Moving along
   a shelf changes the stage and the room; logging the next chapter is one press
   away without opening anything. */

const NO_ITEMS: MediaListItem[] = [];

function HomeSkeleton() {
  const { t } = useTranslation();
  return (
    <section
      aria-label={t("nav.dashboard")}
      role="status"
      className="flex h-full flex-col justify-end gap-3 overflow-hidden px-gutter pb-8"
    >
      <Skeleton className="h-14 w-2/5" />
      <Skeleton className="h-5 w-1/4" />
      <Skeleton className="h-5 w-1/2" />
      <div className="mt-10 flex gap-4">
        {Array.from({ length: 8 }, (_, index) => (
          <Skeleton key={index} className="aspect-[2/3] w-poster shrink-0" />
        ))}
      </div>
    </section>
  );
}

function AddTitle({ variant }: { variant: "primary" | "ghost" }) {
  const { t } = useTranslation();
  return (
    <AddMediaDialog
      trigger={
        <Button variant={variant} size={variant === "ghost" ? "sm" : "md"}>
          <Plus size={16} aria-hidden="true" />
          {t("dashboard.quickAdd")}
        </Button>
      }
    />
  );
}

function Shelf({
  title,
  items,
  litId,
  covers,
}: {
  title: string;
  items: MediaListItem[];
  litId: string | undefined;
  covers: Map<string, AssetView>;
}) {
  return (
    <section className="snap-start">
      <h2 className="px-gutter text-md font-bold text-text-primary">{title}</h2>
      <ul className="no-scrollbar flex gap-4 overflow-x-auto scroll-px-gutter px-gutter pb-7 pt-3">
        {items.map((item) => (
          <li key={item.id} className="w-poster shrink-0">
            <PosterLink
              item={item}
              cover={covers.get(item.cover_asset_id ?? "")}
              named
              lit={item.id === litId}
              morph={false}
            />
          </li>
        ))}
      </ul>
    </section>
  );
}

export function DashboardPage() {
  const { t } = useTranslation();
  const { data, isLoading, isError, refetch } = useDashboardSummaryQuery();

  const reading = data?.continue_watching ?? NO_ITEMS;
  const added = data?.recently_added ?? NO_ITEMS;
  const completed = data?.recently_completed ?? NO_ITEMS;
  const { hiddenShelves } = useLook();
  const all = useMemo(() => [...reading, ...added, ...completed], [reading, added, completed]);

  const { lit, bind } = useSpotlight(all);
  const detail = useMediaDetailQuery(lit?.id ?? "").data;
  useRoomArt(lit ? detail : null, true);

  const coverIds = useMemo(() => all.flatMap((item) => item.cover_asset_id ?? []), [all]);
  const { data: assets } = useAssetViews(coverIds);
  const covers = useMemo(() => new Map((assets ?? []).map((a) => [a.id, a])), [assets]);

  // Resolved on its own too, so the title page opens with it ready.
  const { data: litCover } = useAssetViews(lit?.cover_asset_id ? [lit.cover_asset_id] : []);

  if (isLoading) return <HomeSkeleton />;

  if (isError) {
    return (
      <EmptyState
        icon={LayoutDashboard}
        title={t("dashboard.errorTitle")}
        hint={t("dashboard.errorHint")}
        action={
          <Button variant="secondary" onClick={() => void refetch()}>
            <RefreshCcw size={16} aria-hidden="true" />
            {t("dashboard.retry")}
          </Button>
        }
      />
    );
  }

  if (!lit) {
    return (
      <EmptyState
        icon={Library}
        title={t("dashboard.emptyTitle")}
        hint={t("dashboard.emptyHint")}
        className="h-full"
        action={
          <div className="flex gap-3">
            <AddTitle variant="primary" />
            <ImportFileDialog
              trigger={
                <Button variant="secondary">
                  <Upload size={16} aria-hidden="true" />
                  {t("library.import")}
                </Button>
              }
            />
          </div>
        }
      />
    );
  }

  const shelves = [
    { id: "continue" as const, items: reading },
    { id: "added" as const, items: added },
    { id: "completed" as const, items: completed },
  ].filter((shelf) => shelf.items.length > 0 && !hiddenShelves.includes(shelf.id));

  return (
    <div className="flex h-full min-h-[30rem] flex-col">
      <div className="flex min-h-0 flex-1 items-end justify-between gap-10 px-gutter pb-5 pt-1">
        <section
          key={lit.id}
          aria-label={t("dashboard.focused")}
          className="reveal flex min-h-0 max-w-[54rem] flex-1 flex-col items-start gap-3"
        >
          <MediaSummary item={lit} synopsis={detail?.synopsis}>
            <LogNextButton item={lit} />
            <Button asChild variant="secondary">
              <Link to={`/library/${lit.id}`} viewTransition>
                {t("dashboard.open")}
              </Link>
            </Button>
          </MediaSummary>
        </section>
        <Book
          key={`book-${lit.id}`}
          title={lit.title}
          contentType={lit.content_type}
          cover={litCover?.[0] ?? covers.get(lit.cover_asset_id ?? "")}
          progress={lit.progress}
          page={lit.progress.next_label ? unitLabel(lit.progress.next_label, t) : null}
          viewTransitionName="book"
          className="book-home"
        />
      </div>

      <div className="relative shrink-0">
        <div className="absolute end-[var(--gutter)] top-0 z-10 flex gap-1">
          <AddTitle variant="ghost" />
          <Button
            variant="ghost"
            size="sm"
            onClick={() => window.dispatchEvent(new Event("mylore:open-quick-capture"))}
          >
            <Zap size={16} aria-hidden="true" />
            {t("dashboard.quickCapture")}
          </Button>
        </div>
        {/* One shelf in view, with the next one's heading showing below it. */}
        <div
          {...bind}
          className="no-scrollbar snap-y snap-mandatory overflow-y-auto"
          style={{
            height: `calc(var(--poster) * 1.5 + ${shelves.length > 1 ? "6.5rem" : "4.5rem"})`,
          }}
        >
          {shelves.map((shelf) => (
            <Shelf
              key={shelf.id}
              title={t(`dashboard.${shelf.id}`)}
              items={shelf.items}
              litId={lit.id}
              covers={covers}
            />
          ))}
        </div>
      </div>
    </div>
  );
}
