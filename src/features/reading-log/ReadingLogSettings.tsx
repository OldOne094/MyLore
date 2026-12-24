import { open } from "@tauri-apps/plugin-dialog";
import { FolderOpen, RefreshCcw } from "lucide-react";
import { useMutation, useQueryClient } from "@tanstack/react-query";
import { useTranslation } from "react-i18next";
import { Button, useToast } from "@/components/ui";
import { syncReadingLog, useReadingLogFolder, useSetReadingLogFolder, useSyncReport } from "./api";

export function ReadingLogSettings() {
  const { t } = useTranslation();
  const toast = useToast();
  const queryClient = useQueryClient();
  const { data: folder } = useReadingLogFolder();
  const setFolder = useSetReadingLogFolder();
  const sync = useMutation({ mutationFn: () => syncReadingLog(queryClient) });
  const report = useSyncReport();
  const busy = setFolder.isPending || sync.isPending;

  const choose = async () => {
    const path = await open({ directory: true, title: t("readingLog.choose") });
    if (typeof path !== "string") return;
    setFolder.mutate(path, {
      onError: () => toast.error({ title: t("readingLog.folderError") }),
    });
  };

  if (!folder) {
    return (
      <Button variant="secondary" disabled={busy} onClick={() => void choose()}>
        <FolderOpen size={16} aria-hidden="true" />
        {t("readingLog.choose")}
      </Button>
    );
  }

  const news = report
    ? [
        report.added.length > 0 && t("readingLog.added", { count: report.added.length }),
        report.updated.length > 0 && t("readingLog.updated", { count: report.updated.length }),
      ].filter(Boolean)
    : [];

  return (
    <div className="flex flex-col gap-3">
      <p dir="ltr" className="break-all text-start text-sm font-medium text-text-primary">
        {folder}
      </p>
      <div className="flex flex-wrap gap-2">
        <Button
          disabled={busy}
          onClick={() =>
            sync.mutate(undefined, {
              onError: () => toast.error({ title: t("readingLog.syncError") }),
            })
          }
        >
          <RefreshCcw size={15} aria-hidden="true" className={busy ? "animate-spin" : undefined} />
          {busy ? t("readingLog.syncing") : t("readingLog.syncNow")}
        </Button>
        <Button variant="secondary" disabled={busy} onClick={() => void choose()}>
          {t("readingLog.change")}
        </Button>
        <Button
          variant="ghost"
          disabled={busy}
          onClick={() =>
            setFolder.mutate(null, {
              onError: () => toast.error({ title: t("readingLog.folderError") }),
            })
          }
        >
          {t("readingLog.stop")}
        </Button>
      </div>
      <div role="status" className="text-sm text-text-secondary">
        {report && !busy ? (
          <>
            {news.length > 0
              ? news.map((line) => <p key={String(line)}>{line}</p>)
              : report.failed.length === 0 &&
                report.questions.length === 0 && <p>{t("readingLog.upToDate")}</p>}
            {report.failed.length > 0 ? (
              <div className="mt-1">
                <p className="text-danger">{t("readingLog.failed")}</p>
                <ul dir="ltr" className="text-start">
                  {report.failed.map((failure) => (
                    <li key={failure.file}>
                      {failure.file}: {failure.reason}
                    </li>
                  ))}
                </ul>
              </div>
            ) : null}
          </>
        ) : null}
      </div>
    </div>
  );
}
