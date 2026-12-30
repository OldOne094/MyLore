import { BookOpenText, RefreshCcw } from "lucide-react";
import { useTranslation } from "react-i18next";
import { Link } from "react-router";
import type { ReadingHistory as History } from "@/api";
import { Button, EmptyState, Skeleton } from "@/components/ui";
import { formatDate, formatDuration } from "@/lib/format";
import { useReadingHistory } from "./api";
import { lastDays } from "./days";

const SHOWN_DAYS = 30;
const SHOWN_SESSIONS = 6;
/** Local midnight, so a plain date never slips a day in a western time zone. */
const asLocal = (date: string) => `${date}T00:00:00`;

function HistoryBody({ history }: { history: History }) {
  const { t } = useTranslation();
  const days = lastDays(history.days, SHOWN_DAYS);
  const longest = Math.max(...days.map((day) => day.seconds));

  return (
    <div className="grid gap-x-14 gap-y-8 lg:grid-cols-[minmax(0,1.7fr)_minmax(14rem,1fr)]">
      <div className="lg:col-span-2">
        <p className="text-lg font-semibold tabular-nums text-text-primary">
          {t("readingLog.total", {
            count: history.days.length,
            time: formatDuration(history.total_seconds, t),
          })}
        </p>
        {history.synced_at ? (
          <p className="text-sm text-text-secondary">
            {t("readingLog.synced", { date: formatDate(history.synced_at) })}
          </p>
        ) : null}
      </div>

      <section>
        <h2 className="text-md font-bold text-text-primary">{t("readingLog.daily")}</h2>
        <div
          role="img"
          aria-label={t("readingLog.dailyAria", { time: formatDuration(longest, t) })}
          className="mt-4 flex h-36 items-end gap-1 border-b border-border-strong"
        >
          {days.map((day) => (
            <span
              key={day.date}
              title={t("readingLog.dayBar", {
                date: formatDate(asLocal(day.date), { day: "numeric", month: "long" }),
                time: formatDuration(day.seconds, t),
              })}
              className="group flex h-full flex-1 items-end"
            >
              <span
                className="w-full rounded-t-[0.2rem] bg-accent group-hover:bg-accent-hover"
                style={{
                  height: day.seconds > 0 ? `${Math.max(3, (day.seconds / longest) * 100)}%` : 0,
                }}
              />
            </span>
          ))}
        </div>
        <p className="mt-1.5 flex justify-between text-sm tabular-nums text-text-secondary">
          {[days[0], days[days.length - 1]].map((day) => (
            <span key={day.date}>
              {formatDate(asLocal(day.date), { day: "numeric", month: "short" })}
            </span>
          ))}
        </p>
      </section>

      <section>
        <h2 className="text-md font-bold text-text-primary">{t("readingLog.sessions")}</h2>
        <ul className="mt-3 flex flex-col gap-2 tabular-nums">
          {history.sessions.slice(0, SHOWN_SESSIONS).map((session, index) => (
            <li key={index} className="flex justify-between gap-4">
              <span>
                {formatDate(session.started_at, {
                  weekday: "short",
                  day: "numeric",
                  month: "long",
                })}
              </span>
              <span className="text-text-secondary">{formatDuration(session.seconds, t)}</span>
            </li>
          ))}
        </ul>
      </section>
    </div>
  );
}

/** The "Reading log" tab of one title. */
export function ReadingHistory({ mediaId }: { mediaId: string }) {
  const { t } = useTranslation();
  const { data, isPending, isError, refetch } = useReadingHistory(mediaId);

  if (isPending) return <Skeleton className="h-56 w-full" />;
  if (isError) {
    return (
      <EmptyState
        icon={RefreshCcw}
        title={t("readingLog.errorTitle")}
        action={<Button onClick={() => void refetch()}>{t("readingLog.retry")}</Button>}
      />
    );
  }
  if (!data?.session_count) {
    return (
      <EmptyState
        icon={BookOpenText}
        title={t("readingLog.emptyTitle")}
        hint={t("readingLog.emptyHint")}
        action={
          <Button asChild variant="secondary">
            <Link to="/settings">{t("readingLog.openSettings")}</Link>
          </Button>
        }
      />
    );
  }
  return <HistoryBody history={data} />;
}

/** The whole library's reading time, on the statistics page. Absent until an
    e-reader has synced something. */
export function ReadingLogStats() {
  const { data } = useReadingHistory(null);
  if (!data?.session_count) return null;
  return (
    <div className="mt-4 rounded-lg border border-border-subtle bg-bg-raised p-5 shadow-sm">
      <HistoryBody history={data} />
    </div>
  );
}
