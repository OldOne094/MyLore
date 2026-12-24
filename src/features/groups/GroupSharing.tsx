/* MISSION-117 — How a group leaves this device.

   One panel for everything transport-shaped: the shared key's state, the relay
   set (owner-only, per ARCHITECTURE §6), and the manual `group_state.json` file —
   the seam that carries shelves and members, which the relay sync does not. The
   panel states which is which, because assuming the sync moves shelves would be
   wrong. */

import { useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import {
  Button,
  Dialog,
  DialogContent,
  DialogTitle,
  TextareaField,
  useToast,
} from "@/components/ui";
import { cn } from "@/lib/cn";
import type { RelayStatus } from "@/api";
import {
  useExportGroupFile,
  useGroupKeyStatusQuery,
  useGroupRelaysQuery,
  useImportGroupFile,
  useRotateGroupKey,
  useSetGroupRelays,
} from "@/features/groups/api";

export interface GroupSharingProps {
  groupId: string;
  groupName: string;
  p2p: boolean;
  isOwner: boolean;
}

export function GroupSharing({ groupId, groupName, p2p, isOwner }: GroupSharingProps) {
  const { t } = useTranslation();
  const toast = useToast();

  const keyStatus = useGroupKeyStatusQuery(groupId);
  const relaysQuery = useGroupRelaysQuery(groupId, p2p);
  const setRelays = useSetGroupRelays(groupId);
  const rotateKey = useRotateGroupKey(groupId);
  const exportFile = useExportGroupFile();
  const importFile = useImportGroupFile();

  const [draft, setDraft] = useState<string | null>(null);
  const [confirmRotate, setConfirmRotate] = useState(false);
  const fileInput = useRef<HTMLInputElement>(null);

  const relays = relaysQuery.data?.relays ?? [];
  const pending = relaysQuery.data?.pending ?? 0;
  const status = relaysQuery.data?.status ?? [];
  const text = draft ?? relays.join("\n");
  const statusByUrl = new Map<string, RelayStatus>(status.map((entry) => [entry.url, entry]));
  const noneReachable =
    relays.length > 0 && relays.every((url) => !statusByUrl.get(url)?.reachable);

  const onExport = () => {
    exportFile.mutate(
      { groupId, fileName: `${groupName}.group.json` },
      {
        onSuccess: (report) => {
          if (!report) return;
          toast.success({
            title: t("groupsPage.exportToast", {
              groups: report.groups,
              members: report.members,
              shelf: report.shelf,
              notes: report.notes,
            }),
          });
        },
        onError: () => toast.error({ title: t("groupsPage.exportErrorToast") }),
      },
    );
  };

  const onFilePicked = (file: File | undefined) => {
    if (!file) return;
    const reader = new FileReader();
    reader.onload = () => {
      importFile.mutate(String(reader.result ?? ""), {
        onSuccess: (report) =>
          toast.success({
            title: t("groupsPage.importToast", {
              groups: report.groups,
              shelf: report.shelf,
              notes: report.notes,
              skipped: report.skipped,
            }),
          }),
        onError: () => toast.error({ title: t("groupsPage.importErrorToast") }),
      });
    };
    reader.onerror = () => toast.error({ title: t("groupsPage.importErrorToast") });
    reader.readAsText(file);
  };

  return (
    <section
      aria-label={t("groupsPage.sharingHeading")}
      className="rounded-md border border-border-subtle bg-bg-surface p-4"
    >
      <h2 className="text-sm font-semibold text-text-primary">{t("groupsPage.sharingHeading")}</h2>

      {p2p ? (
        <div className="mt-4">
          <div className="flex flex-wrap items-center justify-between gap-2">
            <h3 className="text-sm font-medium text-text-primary">
              {t("groupsPage.encryptionHeading")}
            </h3>
            {isOwner ? (
              <Button size="sm" variant="secondary" onClick={() => setConfirmRotate(true)}>
                {t("groupsPage.rotateKey")}
              </Button>
            ) : null}
          </div>
          <p className="mt-1 text-sm text-text-secondary">
            {keyStatus.data?.has_key
              ? t("groupsPage.keyPresent", { id: keyStatus.data.key_id ?? "" })
              : t("groupsPage.keyAbsent")}
          </p>
        </div>
      ) : (
        <p className="mt-2 text-sm text-text-tertiary">{t("groupsPage.p2pUnavailable")}</p>
      )}

      {p2p ? (
        <div className="mt-4">
          <TextareaField
            label={t("groupsPage.relaysLabel")}
            value={text}
            rows={3}
            placeholder="wss://relay.example.com"
            disabled={!isOwner}
            onChange={(event) => setDraft(event.target.value)}
          />
          <p className="mt-2 text-sm text-text-tertiary">
            {isOwner ? t("groupsPage.relaysHint") : t("groupsPage.relaysOwnerOnly")}
          </p>
          {pending > 0 ? (
            <p className="mt-1 text-sm text-text-secondary">
              {t("groupsPage.pendingCount", { count: pending })}
            </p>
          ) : null}
          {relays.length > 0 ? (
            <div className="mt-3">
              <h4 className="text-xs font-medium text-text-secondary">
                {t("groupsPage.relayStatusHeading")}
              </h4>
              <ul className="mt-1 flex flex-col gap-1">
                {relays.map((url) => {
                  const reachable = statusByUrl.get(url)?.reachable ?? false;
                  return (
                    <li key={url} className="flex items-center gap-2 text-xs">
                      <span
                        aria-hidden
                        className={cn(
                          "size-1.5 shrink-0 rounded-full",
                          reachable ? "bg-ok" : "bg-danger",
                        )}
                      />
                      <span className="truncate font-mono text-text-secondary">{url}</span>
                      <span
                        className={cn("shrink-0", reachable ? "text-text-tertiary" : "text-danger")}
                      >
                        {t(reachable ? "groupsPage.relayUp" : "groupsPage.relayDown")}
                      </span>
                    </li>
                  );
                })}
              </ul>
              {/* Nothing can leave while every relay is down; say so where the
                  relay set is set, not only after a failed-looking sync. */}
              {pending > 0 && noneReachable ? (
                <p className="mt-2 text-xs text-danger">{t("groupsPage.syncQueued")}</p>
              ) : null}
            </div>
          ) : null}
          {isOwner ? (
            <div className="mt-3 flex justify-end">
              <Button
                size="sm"
                variant="secondary"
                disabled={setRelays.isPending || draft === null}
                onClick={() => {
                  setRelays.mutate(
                    text
                      .split("\n")
                      .map((line) => line.trim())
                      .filter(Boolean),
                    {
                      onSuccess: () => {
                        setDraft(null);
                        toast.success({ title: t("groupsPage.relaysSaved") });
                      },
                      onError: (error) => toast.error({ title: String(error) }),
                    },
                  );
                }}
              >
                {t("groupsPage.saveRelays")}
              </Button>
            </div>
          ) : null}
        </div>
      ) : null}

      <div className="mt-4 border-t border-border-subtle pt-4">
        <h3 className="text-sm font-medium text-text-primary">{t("groupsPage.groupFileLabel")}</h3>
        <p className="mt-1 text-sm text-text-secondary">{t("groupsPage.groupFileHint")}</p>
        <div className="mt-3 flex flex-wrap gap-2">
          <Button size="sm" variant="secondary" disabled={exportFile.isPending} onClick={onExport}>
            {t("groupsPage.exportGroup")}
          </Button>
          <Button
            size="sm"
            variant="secondary"
            disabled={importFile.isPending}
            onClick={() => fileInput.current?.click()}
          >
            {t("groupsPage.importGroup")}
          </Button>
          <input
            ref={fileInput}
            type="file"
            accept="application/json,.json"
            className="hidden"
            aria-label={t("groupsPage.importGroup")}
            onChange={(event) => {
              onFilePicked(event.target.files?.[0]);
              event.target.value = "";
            }}
          />
        </div>
      </div>

      <Dialog open={confirmRotate} onOpenChange={setConfirmRotate}>
        <DialogContent closeLabel={t("a11y.close")}>
          <DialogTitle>{t("groupsPage.rotateTitle")}</DialogTitle>
          <p className="mt-2 text-sm text-text-secondary">{t("groupsPage.rotateBody")}</p>
          <div className="mt-6 flex justify-end gap-2">
            <Button variant="secondary" onClick={() => setConfirmRotate(false)}>
              {t("groupsPage.cancel")}
            </Button>
            <Button
              variant="danger"
              disabled={rotateKey.isPending}
              onClick={() =>
                rotateKey.mutate(undefined, {
                  onSuccess: () => {
                    setConfirmRotate(false);
                    toast.info({ title: t("groupsPage.rotateToast") });
                  },
                  onError: (error) => toast.error({ title: String(error) }),
                })
              }
            >
              {t("groupsPage.rotateConfirm")}
            </Button>
          </div>
        </DialogContent>
      </Dialog>
    </section>
  );
}
