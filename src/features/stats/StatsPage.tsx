import { useState } from "react";
import {
  BarChart3,
  BookOpen,
  CheckCircle2,
  Clock,
  Download,
  Heart,
  Library,
  Percent,
  RefreshCcw,
  Star,
  type LucideIcon,
} from "lucide-react";
import { useTranslation } from "react-i18next";
import { Button, EmptyState, Skeleton, useToast } from "@/components/ui";
import { ReadingSection } from "@/features/reading/ReadingSection";
import { ReadingLogStats } from "@/features/reading-log/ReadingHistory";
import { DistributionChart } from "./DistributionChart";
import { DonutChart } from "./DonutChart";
import { exportStatsCard } from "./ShareableStatsCard";
import { useProfile } from "@/profile/ProfileContext";
import { useStatsSummaryQuery, type StatsView } from "./api";

/* MISSION-080 — Stats page (REQ-STAT-001). A calm overview of the tracked
   library: stat cards with tabular numbers (titles, completion, average
   rating, favorites, consumption) plus four small distribution charts. Charts
   are hand-rolled horizontal bars so the page stays dependency-light, RTL-safe
   (logical properties), and uses the shared accent token. */

const EMPTY_STATS: StatsView = {
  total: 0,
  status_counts: [],
  content_type_counts: [],
  rating_counts: [],
  avg_rating: null,
  favorites: 0,
  completed_media: 0,
  completion_rate: null,
  avg_percent: null,
  consumed_minutes: 0,
  consumed_hours: 0,
  consumed_pages: 0,
  year_counts: [],
};

function formatHours(hours: number): string {
  const rounded = Math.round(hours * 10) / 10;
  return Number.isInteger(rounded) ? String(Math.round(rounded)) : rounded.toFixed(1);
}

function StatsSkeleton() {
  const { t } = useTranslation();
  return (
    <section aria-label={t("nav.stats")} role="status" className="px-gutter py-6">
      <div className="mx-auto w-full max-w-6xl">
        <div className="mb-5 flex items-center gap-3">
          <Skeleton className="size-11 rounded-xl" />
          <div className="flex flex-col gap-2">
            <Skeleton className="h-5 w-44" />
            <Skeleton className="h-3 w-64" />
          </div>
        </div>
        <div className="grid gap-4 sm:grid-cols-2 lg:grid-cols-4">
          {Array.from({ length: 7 }, (_, index) => (
            <div key={index} className="rounded-lg bg-bg-raised p-4">
              <Skeleton className="h-3 w-20" />
              <Skeleton className="mt-3 h-6 w-12" />
            </div>
          ))}
        </div>
        <div className="mt-4 grid gap-4 lg:grid-cols-2">
          {Array.from({ length: 4 }, (_, index) => (
            <div key={index} className="rounded-lg bg-bg-raised p-4">
              <Skeleton className="h-4 w-24" />
              <div className="mt-3 flex flex-col gap-2">
                <Skeleton className="h-2.5" />
                <Skeleton className="h-2.5 w-4/5" />
                <Skeleton className="h-2.5 w-3/5" />
              </div>
            </div>
          ))}
        </div>
      </div>
    </section>
  );
}

function StatCard({
  label,
  value,
  suffix,
  icon: Icon,
}: {
  label: string;
  value: string;
  suffix?: string;
  icon: LucideIcon;
}) {
  return (
    <div className="rounded-lg border border-border-subtle bg-bg-raised p-4 shadow-sm">
      <div className="flex items-start justify-between gap-3">
        <div className="min-w-0">
          <p className="text-xs font-semibold uppercase tracking-wide text-text-secondary">
            {label}
          </p>
          <p className="mt-2 truncate text-2xl font-bold leading-none text-text-primary tabular-nums">
            {value}
            {suffix ? (
              <span className="ms-1 text-sm font-medium text-text-secondary">{suffix}</span>
            ) : null}
          </p>
        </div>
        <span className="flex size-9 shrink-0 items-center justify-center rounded-lg bg-accent-soft text-accent">
          <Icon size={18} aria-hidden="true" />
        </span>
      </div>
    </div>
  );
}

export function StatsPage() {
  const { t } = useTranslation();
  const { data, isLoading, isError, refetch } = useStatsSummaryQuery();
  const { profile } = useProfile();
  const toast = useToast();
  const [exporting, setExporting] = useState(false);

  if (isLoading) return <StatsSkeleton />;

  if (isError) {
    return (
      <EmptyState
        icon={BarChart3}
        title={t("stats.errorTitle")}
        hint={t("stats.errorHint")}
        action={
          <Button variant="secondary" onClick={() => void refetch()}>
            <RefreshCcw size={16} aria-hidden="true" />
            {t("stats.retry")}
          </Button>
        }
      />
    );
  }

  const stats = data ?? EMPTY_STATS;

  const handleExport = async () => {
    setExporting(true);
    try {
      await exportStatsCard({
        stats,
        profile,
        year: new Date().getFullYear(),
        topType: stats.content_type_counts[0]
          ? t(`contentType.${stats.content_type_counts[0].key}`, {
              defaultValue: stats.content_type_counts[0].key,
            })
          : undefined,
      });
      toast.success({ title: t("stats.exportSuccess") });
    } catch {
      toast.error({ title: t("stats.exportFailed") });
    } finally {
      setExporting(false);
    }
  };

  if (stats.total === 0) {
    return (
      <EmptyState icon={BarChart3} title={t("stats.emptyTitle")} hint={t("stats.emptyHint")} />
    );
  }

  const completionRate =
    stats.completion_rate === null ? "—" : `${Math.round(stats.completion_rate * 100)}%`;
  const avgRating = stats.avg_rating === null ? "—" : stats.avg_rating.toFixed(1);

  return (
    <section aria-label={t("nav.stats")} className="px-gutter py-6">
      <div className="mx-auto w-full max-w-6xl">
        <div className="mb-5 flex flex-wrap items-center justify-between gap-3">
          <div className="flex min-w-0 items-center gap-3">
            <span className="flex size-11 shrink-0 items-center justify-center rounded-xl bg-accent-soft text-accent shadow-sm">
              <BarChart3 size={20} aria-hidden="true" />
            </span>
            <div className="min-w-0">
              <h2 className="font-display text-lg font-bold text-text-primary">
                {t("stats.title")}
              </h2>
              <p className="text-sm text-text-secondary">{t("stats.subtitle")}</p>
            </div>
          </div>
          <Button
            variant="secondary"
            size="sm"
            disabled={exporting}
            onClick={() => void handleExport()}
          >
            <Download size={14} aria-hidden="true" />
            {exporting ? t("stats.exporting") : t("stats.exportImage")}
          </Button>
        </div>

        <div className="grid gap-4 sm:grid-cols-2 lg:grid-cols-4">
          <StatCard icon={Library} label={t("stats.total")} value={String(stats.total)} />
          <StatCard
            icon={CheckCircle2}
            label={t("stats.completed")}
            value={String(stats.completed_media)}
          />
          <StatCard icon={Percent} label={t("stats.completionRate")} value={completionRate} />
          <StatCard
            icon={Star}
            label={t("stats.avgRating")}
            value={avgRating}
            suffix={t("stats.ratingSuffix")}
          />
          <StatCard icon={Heart} label={t("stats.favorites")} value={String(stats.favorites)} />
          <StatCard
            icon={Clock}
            label={t("stats.watched")}
            value={formatHours(stats.consumed_hours)}
            suffix={t("stats.hoursSuffix")}
          />
          <StatCard
            icon={BookOpen}
            label={t("stats.read")}
            value={String(stats.consumed_pages)}
            suffix={t("stats.pagesSuffix")}
          />
        </div>

        <div className="mt-4 grid gap-4 lg:grid-cols-2">
          <DistributionChart
            title={t("stats.byStatus")}
            rows={stats.status_counts}
            emptyLabel={t("stats.noData")}
            format={(key) => t(`coreStatus.${key}`, { defaultValue: key })}
          />
          <div className="rounded-lg border border-border-subtle bg-bg-raised p-4 shadow-sm">
            <h2 className="text-sm font-semibold text-text-primary">{t("stats.byType")}</h2>
            {stats.content_type_counts.some((r) => r.count > 0) ? (
              <DonutChart
                data={stats.content_type_counts.map((row) => ({
                  key: row.key,
                  label: t(`contentType.${row.key}`, { defaultValue: row.key }),
                  count: row.count,
                }))}
                height={180}
              />
            ) : (
              <p className="mt-2 text-sm text-text-secondary">{t("stats.noData")}</p>
            )}
          </div>
          <DistributionChart
            title={t("stats.byRating")}
            rows={stats.rating_counts}
            emptyLabel={t("stats.noData")}
            format={(key) => key}
          />
          <DistributionChart
            title={t("stats.byYear")}
            rows={stats.year_counts}
            emptyLabel={t("stats.noData")}
            format={(key) => key}
          />
        </div>
        <ReadingLogStats />
        <ReadingSection />
      </div>
    </section>
  );
}
