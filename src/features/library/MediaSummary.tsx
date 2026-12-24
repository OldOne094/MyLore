import { Play } from "lucide-react";
import type { ReactNode } from "react";
import { useTranslation } from "react-i18next";
import type { ProgressSummary } from "@/api";
import { Button } from "@/components/ui";
import { cn } from "@/lib/cn";
import type { MediaListItem } from "./api";
import { ProgressBar } from "./ProgressBar";
import { progressText, useMarkNext } from "./progress";

/* What the user needs to know about one title at a glance: shared by the home
   stage, the library's side pane and the title page. */

export function MediaFacts({
  item,
}: {
  item: Pick<MediaListItem, "content_type" | "pub_status" | "release_year">;
}) {
  const { t } = useTranslation();
  return (
    <p className="flex flex-wrap gap-x-5 gap-y-1 text-base font-medium text-text-secondary">
      <span>{t(`contentType.${item.content_type}`)}</span>
      <span>{t(`pubStatus.${item.pub_status}`)}</span>
      {item.release_year ? <span className="tabular-nums">{item.release_year}</span> : null}
    </p>
  );
}

export function MediaProgress({ progress }: { progress: ProgressSummary }) {
  const { t } = useTranslation();
  const text = progressText(progress, t);
  if (!text) return null;
  return (
    <div className="flex w-full max-w-md items-center gap-4 text-sm font-medium tabular-nums">
      <span className="shrink-0">{text}</span>
      <ProgressBar percent={progress.percent} className="flex-1" />
    </div>
  );
}

/** The one main action of a title: log the next chapter or episode. */
export function LogNextButton({
  item,
}: {
  item: Pick<MediaListItem, "id" | "content_type" | "progress">;
}) {
  const next = useMarkNext(item);
  if (!next.label) return null;
  return (
    <Button onClick={next.run} disabled={next.isPending}>
      <Play size={15} aria-hidden="true" className="rtl:rotate-180" />
      {next.label}
    </Button>
  );
}

export function MediaSummary({
  item,
  synopsis,
  brief = false,
  children,
}: {
  item: MediaListItem;
  synopsis?: string | null;
  /** Without the synopsis: the covers beside it are the subject. */
  brief?: boolean;
  children?: ReactNode;
}) {
  return (
    <>
      <h2
        dir="auto"
        className={cn(
          "shrink-0 font-extrabold leading-snug text-text-primary",
          brief
            ? "line-clamp-1 text-[clamp(1.5rem,2.8vw,2.75rem)]"
            : "line-clamp-2 text-balance text-[clamp(1.9rem,4.6vw,4.5rem)]",
        )}
      >
        {item.title}
      </h2>
      <MediaFacts item={item} />
      {synopsis && !brief ? (
        <p
          dir="auto"
          className={cn(
            "max-w-[62ch] text-pretty text-md text-text-primary [@media(max-height:44rem)]:hidden",
            brief ? "line-clamp-2" : "line-clamp-3",
          )}
        >
          {synopsis}
        </p>
      ) : null}
      <MediaProgress progress={item.progress} />
      <div className="mt-1 flex flex-wrap gap-3">{children}</div>
    </>
  );
}
