import { useCallback, useEffect, useRef, useState } from "react";
import { useQueryClient } from "@tanstack/react-query";
import { useTranslation } from "react-i18next";
import {
  Button,
  Dialog,
  DialogContent,
  DialogDescription,
  DialogTitle,
  useToast,
} from "@/components/ui";
import { syncReadingLog, useResolveLogQuestion, useSyncReport } from "./api";

/* Keeps the library in step with the e-reader without being asked: at launch
   and whenever the user comes back to the window. Only news is announced, and a
   book that merely resembles a title here is asked about, never guessed. */

const MIN_GAP_MS = 20_000;

export function ReadingLogSync() {
  const { t } = useTranslation();
  const toast = useToast();
  const queryClient = useQueryClient();
  const report = useSyncReport();
  const resolve = useResolveLogQuestion();
  const [postponed, setPostponed] = useState<ReadonlySet<string>>(new Set());
  const lastRun = useRef(-Infinity);
  const complained = useRef(false);

  const run = useCallback(async () => {
    if (performance.now() - lastRun.current < MIN_GAP_MS) return;
    lastRun.current = performance.now();
    try {
      const { added, updated } = await syncReadingLog(queryClient);
      const news = [
        added.length > 0 && t("readingLog.added", { count: added.length }),
        updated.length > 0 && t("readingLog.updated", { count: updated.length }),
      ].filter((line) => line !== false);
      if (news.length > 0) toast.success({ title: news[0], description: news[1] });
    } catch {
      // An unplugged drive fails every time: say so once, Settings has the rest.
      if (!complained.current) toast.error({ title: t("readingLog.syncError") });
      complained.current = true;
    }
  }, [queryClient, t, toast]);

  // `run` changes with the language; the listener must not restart the sync.
  const latest = useRef(run);
  useEffect(() => {
    latest.current = run;
  }, [run]);
  useEffect(() => {
    const sync = () => void latest.current();
    sync();
    window.addEventListener("focus", sync);
    return () => window.removeEventListener("focus", sync);
  }, []);

  const question = report?.questions.find((entry) => !postponed.has(entry.source_id));
  if (!question) return null;

  const postpone = () => setPostponed((previous) => new Set(previous).add(question.source_id));
  const answer = (mediaId: string | null) =>
    resolve.mutate(
      { sourceId: question.source_id, mediaId },
      { onError: () => toast.error({ title: t("readingLog.resolveError") }) },
    );

  return (
    <Dialog open onOpenChange={(open) => (open ? undefined : postpone())}>
      <DialogContent closeLabel={t("a11y.close")} className="max-w-md">
        <DialogTitle>{t("readingLog.questionTitle")}</DialogTitle>
        <DialogDescription>
          {t("readingLog.question", {
            title: question.title,
            candidate: question.candidate.title,
          })}
        </DialogDescription>
        <div className="mt-5 flex flex-wrap gap-2">
          <Button disabled={resolve.isPending} onClick={() => answer(question.candidate.media_id)}>
            {t("readingLog.same")}
          </Button>
          <Button variant="secondary" disabled={resolve.isPending} onClick={() => answer(null)}>
            {t("readingLog.separate")}
          </Button>
          <Button variant="ghost" disabled={resolve.isPending} onClick={postpone}>
            {t("readingLog.later")}
          </Button>
        </div>
      </DialogContent>
    </Dialog>
  );
}
