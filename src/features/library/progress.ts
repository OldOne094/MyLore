/* MISSION-049 — Quick-capture progress. `useMarkNextUnit` advances a media one
   unit through `node_progress_next` and refreshes every cache that renders
   progress (grid cards, detail nodes, tracking, search results). `unreadUnits`
   flattens a content tree to the countable units still to be consumed, which
   drives the popover's "mark up to N" ranges. */

import { useMutation, useQueryClient } from "@tanstack/react-query";
import type { TFunction } from "i18next";
import { useTranslation } from "react-i18next";
import {
  invalidateLibrary,
  node_progress_next,
  node_progress_range,
  tracking_set_position,
} from "@/api";
import { useToast } from "@/components/ui";
import type { ContentNode, ProgressSummary } from "@/api";
import type { MediaListItem } from "./api";
import { consumingStateFor } from "./mediaFields";

/** Unit node kinds that count toward progress (mirrors the backend UNIT_KINDS). */
const UNIT_KINDS = new Set(["episode", "chapter", "node"]);

/** States that take a unit out of the queue (mirrors the backend DONE_STATES). */
const DONE_STATES = new Set(["read", "watched", "skipped"]);

/** Countable unit nodes still to be consumed, in display order. */
export function unreadUnits(nodes: ContentNode[]): ContentNode[] {
  const unread: ContentNode[] = [];
  const walk = (list: ContentNode[]) => {
    for (const node of list) {
      if (UNIT_KINDS.has(node.kind) && !DONE_STATES.has(node.state ?? "")) unread.push(node);
      walk(node.children);
    }
  };
  walk(nodes);
  return unread;
}

/** Short label for a countable node: "E4", "Ch7", "#12" (mirrors backend). */
export function nodeUnitLabel(node: ContentNode): string {
  const raw = node.number?.trim() || (node.position > 0 ? String(node.position) : "");
  if (node.kind === "episode") return raw ? `E${raw}` : "E";
  if (node.kind === "chapter") return raw ? `Ch${raw}` : "Ch";
  return raw ? `#${raw}` : "#";
}

/** A backend unit label ("Ch7", "E4") in the user's language. */
export function unitLabel(raw: string, t: TFunction): string {
  const [, kind, number] = /^(Ch|E)(.+)$/.exec(raw) ?? [];
  if (!number) return raw;
  return t(kind === "Ch" ? "progress.chapter" : "progress.episode", { number });
}

/** Where the user is, as text: "12 of 40", or just the number when the total is
    unknown. `null` before anything was read. */
export function progressText(progress: ProgressSummary, t: TFunction): string | null {
  const { completed, total } = progress;
  if (total > 0) return t("progress.ofTotal", { completed, total });
  return completed > 0 ? t("progress.countOnly", { completed }) : null;
}

/** Set "I finished number N" for a title without a chapter list. */
export function useSetPosition(mediaId: string) {
  const { t } = useTranslation();
  const queryClient = useQueryClient();
  const toast = useToast();
  return useMutation({
    mutationFn: (position: number) => tracking_set_position({ mediaId, position }),
    onSuccess: () => invalidateLibrary(queryClient),
    onError: () => toast.error({ title: t("progress.setErrorToast") }),
  });
}

/** Advance one unit. Resolves with the refreshed summary view, or `null` when
    there is nothing left to mark (callers surface the "all caught up" toast). */
export function useMarkNextUnit() {
  const { t } = useTranslation();
  const queryClient = useQueryClient();
  const toast = useToast();
  return useMutation({
    mutationFn: (mediaId: string) => node_progress_next({ mediaId: mediaId }),
    onSuccess: () => invalidateLibrary(queryClient),
    onError: () => toast.error({ title: t("progress.setErrorToast") }),
  });
}

/** The "log the next unit" action for one title. `label` is null when nothing
    is left, and the caller shows no button. */
export function useMarkNext(item: Pick<MediaListItem, "id" | "content_type" | "progress">) {
  const { t } = useTranslation();
  const toast = useToast();
  const markNext = useMarkNextUnit();
  // A title without a chapter list has a next number but no next node.
  const { next_label } = item.progress;
  const watched = consumingStateFor(item.content_type) === "watched";
  return {
    label: next_label
      ? t(watched ? "progress.toggleWatched" : "progress.toggleRead", {
          label: unitLabel(next_label, t),
        })
      : null,
    unit: next_label ? unitLabel(next_label, t) : null,
    isPending: markNext.isPending,
    run: () =>
      markNext.mutate(item.id, {
        onSuccess: (view) => {
          if (!view) toast.info({ title: t("quick.allCaughtUp") });
        },
      }),
  };
}

/** Mark every node between `fromId` and `toId` (in display order) with the
    consuming state, then refresh progress caches. */
export function useMarkRange(mediaId: string) {
  const { t } = useTranslation();
  const queryClient = useQueryClient();
  const toast = useToast();
  return useMutation({
    mutationFn: ({ fromId, toId, state }: { fromId: string; toId: string; state: string }) =>
      node_progress_range({ mediaId: mediaId, fromId: fromId, toId: toId, nodeState: state }),
    onSuccess: () => invalidateLibrary(queryClient),
    onError: () => toast.error({ title: t("progress.rangeErrorToast") }),
  });
}
