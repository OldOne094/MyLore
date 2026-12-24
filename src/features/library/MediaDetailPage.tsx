import { useState } from "react";
import {
  ArrowLeft,
  Check,
  FileText,
  ListTree,
  RefreshCcw,
  Star,
  Activity,
  BookOpenText,
  Pencil,
  Trash2,
} from "lucide-react";
import { useTranslation } from "react-i18next";
import { Link, useNavigate, useParams } from "react-router";
import {
  Badge,
  Button,
  EmptyState,
  Skeleton,
  Tabs,
  TabsContent,
  TabsList,
  TabsTrigger,
  useToast,
} from "@/components/ui";
import { useAssetViews, useEnrichMedia, useMediaDetailQuery, useMediaFacetsQuery } from "./api";
import type { EnrichView } from "@/api";
import { EditMediaDialog } from "./EditMediaDialog";
import { NodeTree } from "./NodeTree";
import { TrackingTab } from "./TrackingTab";
import { ReviewTab } from "./ReviewTab";
import { useAcknowledgeWarnings, useReviewQuery } from "./review";
import { EnrichDialog } from "./EnrichDialog";
import { useDeleteMedia, useRestoreTrashItem } from "@/features/trash/api";
import { counterMetaLabelKey, usesCounter, type CounterField } from "./mediaFields";
import { LogNextButton, MediaFacts, MediaProgress } from "./MediaSummary";
import { Book } from "./Book";
import { unitLabel } from "./progress";
import { useRoomArt } from "./spotlight";
import { useTrackingQuery } from "./tracking";
import { ReadingHistory } from "@/features/reading-log/ReadingHistory";

/* MISSION-042 — Media detail page. Hero (cover, title, meta badges, actions)
   above tabbed sections: Overview / Details / Tracking / Review. Overview and
   Details render the aggregate fields; Tracking is the MISSION-048 status
   picker; Review is the MISSION-074 rating/review/notes/tags editor. MISSION-079
   adds the user-owned StoryGraph-style badges to the hero — mood / pace chips
   and content-warning badges with a one-tap acknowledgment stamp. */

type DetailTab = "overview" | "details" | "tracking" | "review" | "history";

const TABS: DetailTab[] = ["overview", "details", "tracking", "review", "history"];

const TAB_ICONS: Record<DetailTab, typeof FileText> = {
  overview: FileText,
  details: ListTree,
  tracking: Activity,
  review: Star,
  history: BookOpenText,
};

function prettyId(raw: string): string {
  return raw.replace(/_/g, " ").replace(/\b\w/g, (char) => char.toUpperCase());
}

/** The runtime counters this title carries, in display order. A type never
    shows a count it cannot use — no chapter count for a film, no page count for
    a series (MISSION-159). */
function counterCells(data: {
  content_type: string;
  pages: number | null;
  ep_count: number | null;
  ch_count: number | null;
  duration_min: number | null;
}): { field: CounterField; value: number }[] {
  const candidates: { field: CounterField; value: number | null }[] = [
    { field: "pages", value: data.pages },
    { field: "epCount", value: data.ep_count },
    { field: "chCount", value: data.ch_count },
    { field: "durationMin", value: data.duration_min },
  ];
  return candidates.flatMap(({ field, value }) =>
    value !== null && usesCounter(data.content_type, field) ? [{ field, value }] : [],
  );
}

function DetailSkeleton() {
  return (
    <div className="flex flex-col gap-6 px-gutter py-6">
      <div className="flex gap-5">
        <Skeleton className="h-56 w-40" />
        <div className="flex flex-1 flex-col gap-3 pt-2">
          <Skeleton className="h-7 w-2/3" />
          <Skeleton className="h-4 w-1/3" />
          <Skeleton className="mt-2 h-4 w-1/2" />
          <Skeleton className="h-4 w-3/4" />
        </div>
      </div>
      <Skeleton className="h-10 w-full" />
      <Skeleton className="h-40 w-full" />
    </div>
  );
}

function MetaCell({ label, value }: { label: string; value: string }) {
  if (!value) return null;
  return (
    <div className="flex flex-col gap-0.5">
      <span className="text-xs uppercase tracking-wide text-text-tertiary">{label}</span>
      <span className="text-sm text-text-primary">{value}</span>
    </div>
  );
}

export function MediaDetailPage() {
  const { t } = useTranslation();
  const { id } = useParams<{ id: string }>();
  const navigate = useNavigate();
  const toast = useToast();
  const [tab, setTab] = useState<DetailTab>("overview");
  const [enrichView, setEnrichView] = useState<EnrichView | null>(null);
  const [editOpen, setEditOpen] = useState(false);
  const { data, isPending, isError, refetch } = useMediaDetailQuery(id ?? "");
  useRoomArt(isPending ? undefined : data, true);
  const { data: covers } = useAssetViews(data?.cover_asset_id ? [data.cover_asset_id] : []);
  const facets = useMediaFacetsQuery();
  const progress = useTrackingQuery(data?.id ?? "").data?.progress;
  const { data: review } = useReviewQuery(data?.id ?? "", data != null);
  const deleteMedia = useDeleteMedia();
  const restoreTrashItem = useRestoreTrashItem();
  const enrichMedia = useEnrichMedia();
  const acknowledgeWarnings = useAcknowledgeWarnings();

  const handleAcknowledge = () => {
    if (!review) return;
    acknowledgeWarnings.mutate(review.media_id, {
      onSuccess: () => toast.success({ title: t("review.warningsAcknowledgeToast") }),
      onError: () => toast.error({ title: t("review.warningsAcknowledgeErrorToast") }),
    });
  };

  const handleEnrich = () => {
    if (!data) return;
    enrichMedia.mutate(data.id, {
      onSuccess: (view) => {
        if (view.changed) {
          setEnrichView(view);
          toast.success({
            title: t("enrich.updatedToast", { title: data.title_main, provider: view.provider }),
          });
        } else {
          toast.success({ title: t("enrich.unchangedToast", { title: data.title_main }) });
        }
      },
      onError: () => toast.error({ title: t("enrich.errorToast", { title: data.title_main }) }),
    });
  };

  const handleDelete = () => {
    if (!data) return;
    deleteMedia.mutate(data.id, {
      onSuccess: (trashId) => {
        navigate("/library");
        toast.success({
          title: t("trash.deletedToast", { count: 1 }),
          action: {
            label: t("trash.undo"),
            onClick: () => {
              void restoreTrashItem.mutateAsync(trashId).then(
                () =>
                  toast.success({
                    title: t("trash.restoredToast", { title: data.title_main }),
                  }),
                () => toast.error({ title: t("trash.restoreErrorToast") }),
              );
            },
          },
        });
      },
      onError: () => toast.error({ title: t("trash.deleteErrorToast") }),
    });
  };

  if (isPending) return <DetailSkeleton />;

  if (isError) {
    return (
      <EmptyState
        icon={RefreshCcw}
        title={t("detail.errorTitle")}
        hint={t("detail.errorHint")}
        action={<Button onClick={() => refetch()}>{t("detail.retry")}</Button>}
      />
    );
  }

  if (!data) {
    return (
      <EmptyState
        icon={RefreshCcw}
        title={t("detail.notFoundTitle")}
        hint={t("detail.notFoundHint")}
      />
    );
  }

  const title = data.title_main;

  return (
    <section
      aria-label={title}
      className="flex h-full min-h-0 items-start gap-6 overflow-y-auto pe-gutter"
    >
      <div className="reveal flex min-w-0 flex-1 flex-col gap-6 pb-10 ps-gutter">
        <Link
          to="/library"
          viewTransition
          className="inline-flex items-center gap-1.5 self-start text-sm text-text-secondary transition-colors duration-150 ease-out hover:text-text-primary"
        >
          <ArrowLeft size={16} aria-hidden="true" className="rtl:rotate-180" />
          {t("detail.backToLibrary")}
        </Link>

        <div className="mt-[clamp(0rem,8vh,6rem)]">
          <div className="flex min-w-0 flex-1 flex-col gap-3">
            <div className="flex flex-col items-start">
              <h1
                dir="auto"
                className="line-clamp-4 text-balance text-[clamp(1.9rem,4.4vw,4.25rem)] font-extrabold leading-snug text-text-primary"
              >
                {title}
              </h1>
              {data.title_original ? (
                <p dir="auto" className="mt-1 text-sm text-text-secondary">
                  {data.title_original}
                </p>
              ) : null}
            </div>
            <MediaFacts item={data} />
            <div className="flex flex-wrap items-center gap-2 empty:hidden">
              {review?.pace ? <Badge variant="neutral">{t(`pace.${review.pace}`)}</Badge> : null}
              {(review?.moods ?? []).map((mood) => (
                <Badge key={mood} variant="accent">
                  {t(`mood.${mood}`)}
                </Badge>
              ))}
              {(review?.content_warnings?.length ?? 0) > 0 && review ? (
                <span className="flex flex-wrap items-center gap-2">
                  {review.content_warnings.map((warning) => (
                    <Badge
                      key={warning}
                      variant="neutral"
                      className="border-danger/30 bg-danger/10 text-danger"
                    >
                      {t(`warning.${warning}`)}
                    </Badge>
                  ))}
                  {review.warnings_acknowledged_at ? (
                    <span className="inline-flex items-center gap-1 text-xs text-text-tertiary">
                      <Check size={12} aria-hidden="true" />
                      {t("review.warningsAcknowledged")}
                    </span>
                  ) : (
                    <Button
                      variant="ghost"
                      size="sm"
                      disabled={acknowledgeWarnings.isPending}
                      onClick={handleAcknowledge}
                      aria-label={t("review.warningsAcknowledgeAria", {
                        title: data.title_main,
                      })}
                    >
                      {t("review.warningsAcknowledge")}
                    </Button>
                  )}
                </span>
              ) : null}
            </div>
            {data.synopsis ? (
              // Scrolls rather than clamps: this is the one place to read it all.
              <p
                dir="auto"
                tabIndex={0}
                className="max-h-[7.5rem] max-w-[68ch] overflow-y-auto text-pretty text-text-primary"
              >
                {data.synopsis}
              </p>
            ) : null}
            {progress ? <MediaProgress progress={progress} /> : null}
            <div className="mt-1 flex flex-wrap items-center gap-2">
              {progress ? (
                <LogNextButton item={{ id: data.id, content_type: data.content_type, progress }} />
              ) : null}
              <Button
                variant="ghost"
                onClick={() => setEditOpen(true)}
                aria-label={t("library.editAria")}
              >
                <Pencil size={15} aria-hidden="true" />
                {t("library.editTitle")}
              </Button>
              {data.provider ? (
                <Button
                  variant="ghost"
                  onClick={handleEnrich}
                  disabled={enrichMedia.isPending}
                  aria-label={t("enrich.refreshAria", { title, provider: data.provider })}
                >
                  <RefreshCcw
                    size={15}
                    aria-hidden="true"
                    className={enrichMedia.isPending ? "animate-spin" : undefined}
                  />
                  {enrichMedia.isPending ? t("enrich.refreshing") : t("enrich.refresh")}
                </Button>
              ) : null}
              <Button
                variant="ghost"
                onClick={handleDelete}
                disabled={deleteMedia.isPending || restoreTrashItem.isPending}
                aria-label={t("trash.deleteAria", { title })}
              >
                <Trash2 size={15} aria-hidden="true" />
                {t("trash.delete")}
              </Button>
            </div>
            {editOpen ? <EditMediaDialog media={data} onOpenChange={setEditOpen} /> : null}
          </div>
        </div>

        <Tabs value={tab} onValueChange={(value) => setTab(value as DetailTab)}>
          <TabsList ariaLabel={title}>
            {TABS.map((value) => {
              const TabIcon = TAB_ICONS[value];
              return (
                <TabsTrigger key={value} value={value}>
                  <span className="inline-flex items-center gap-1.5">
                    <TabIcon size={14} aria-hidden="true" />
                    {t(`detail.${value}`)}
                  </span>
                </TabsTrigger>
              );
            })}
          </TabsList>

          <TabsContent value="overview" className="pt-6">
            <div className="grid grid-cols-2 gap-x-8 gap-y-5 sm:grid-cols-3 lg:grid-cols-4">
              <MetaCell
                label={t("detail.metaFormat")}
                value={data.format ? prettyId(data.format) : ""}
              />
              <MetaCell label={t("detail.metaStatus")} value={t(`pubStatus.${data.pub_status}`)} />
              <MetaCell
                label={t("detail.metaYear")}
                value={data.release_year ? String(data.release_year) : ""}
              />
              <MetaCell label={t("detail.metaLanguage")} value={data.language ?? ""} />
              <MetaCell label={t("detail.metaCountry")} value={data.country ?? ""} />
              {counterCells(data).map(({ field, value }) => (
                <MetaCell
                  key={field}
                  label={t(counterMetaLabelKey(field, data.content_type))}
                  value={
                    field === "durationMin" ? t("nodes.duration", { count: value }) : String(value)
                  }
                />
              ))}
            </div>
            {data.genres.length > 0 && !facets.isPending ? (
              <div className="mt-8 flex flex-col gap-2">
                <h2 className="text-xs uppercase tracking-wide text-text-tertiary">
                  {t("detail.metaGenres")}
                </h2>
                <div className="flex flex-wrap gap-1.5">
                  {data.genres.map((genre) => (
                    <Badge key={genre} variant="neutral">
                      {facets.data?.genres.find(({ id }) => id === genre)?.name ?? prettyId(genre)}
                    </Badge>
                  ))}
                </div>
              </div>
            ) : null}
          </TabsContent>

          <TabsContent value="details" className="pt-6">
            <NodeTree mediaId={data.id} mediaTitle={title} contentType={data.content_type} />
          </TabsContent>

          <TabsContent value="tracking" className="pt-6">
            <TrackingTab mediaId={data.id} />
          </TabsContent>

          <TabsContent value="review" className="pt-6" keepMounted>
            <ReviewTab key={data.id} mediaId={data.id} />
          </TabsContent>

          <TabsContent value="history" className="pt-6">
            <ReadingHistory mediaId={data.id} />
          </TabsContent>
        </Tabs>
      </div>
      <Book
        title={title}
        contentType={data.content_type}
        cover={covers?.[0]}
        progress={progress}
        page={progress?.next_label ? unitLabel(progress.next_label, t) : null}
        viewTransitionName="book"
        className="book-title-page"
      />
      {enrichView ? (
        <EnrichDialog
          view={enrichView}
          open
          onOpenChange={(open) => {
            if (!open) setEnrichView(null);
          }}
        />
      ) : null}
    </section>
  );
}
