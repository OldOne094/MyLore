import { useState } from "react";
import { CheckSquare, Library, Plus, RefreshCcw, SlidersHorizontal, Upload, X } from "lucide-react";
import { useTranslation } from "react-i18next";
import { useNavigate } from "react-router";
import { Button, EmptyState, Skeleton } from "@/components/ui";
import { useMediaFacetsQuery, useMediaListQuery } from "./api";
import { AddMediaDialog } from "./AddMediaDialog";
import { ImportFileDialog } from "@/features/import/ImportFileDialog";
import { LibraryViewSwitcher, type LibraryView } from "./LibraryViewSwitcher";
import { LibraryFlow } from "./LibraryFlow";
import { VirtualizedLibrary } from "./VirtualizedLibrary";
import { LibraryFilterBar } from "./LibraryFilterBar";
import { BulkActionBar } from "./BulkActionBar";
import {
  activeFilterCount,
  DEFAULT_FILTERS,
  DEFAULT_SORT,
  filtersToArgs,
  type LibraryFilters,
  type LibrarySort,
} from "./filters";
import { useLook } from "@/preferences/usePreferences";
import type { LibraryGroupBy } from "./grouping";
import { useStoredState } from "@/lib/useStoredState";

/* MISSION-040/041 — Library landing view: the add flow when empty, a toolbar
   with the Grid / List / Compact density switcher when populated, filter
   panel (type/format/status/genre/tag/year/favorite) + sort menu + group-by,
   per-view skeletons while loading, and a retry on failure. Rendering is
   virtualized. MISSION-045 adds bulk-select mode: a Select toggle flips cards
   and rows into checkboxes and a bottom action bar offers status / tag / list
   / delete (export arrives later). MISSION-078 lets those actions apply to the
   whole filtered selection (server-resolved) with a change summary. */

function AddTitleTrigger() {
  const { t } = useTranslation();
  return (
    <AddMediaDialog
      trigger={
        <Button>
          <Plus size={16} aria-hidden="true" />
          {t("library.add")}
        </Button>
      }
    />
  );
}

function ImportFileTrigger() {
  const { t } = useTranslation();
  return (
    <ImportFileDialog
      trigger={
        <Button variant="secondary">
          <Upload size={16} aria-hidden="true" />
          {t("library.import")}
        </Button>
      }
    />
  );
}

function LibrarySkeleton({ view }: { view: LibraryView }) {
  const { t } = useTranslation();
  if (view === "list" || view === "compact") {
    const dense = view === "compact";
    return (
      <div role="status" aria-label={t("nav.library")} className="px-gutter pt-6">
        {Array.from({ length: 8 }, (_, index) => (
          <div
            key={index}
            className={`mb-2 flex items-center gap-3 rounded-md bg-bg-surface ${dense ? "px-2 py-1" : "px-3 py-2"}`}
          >
            <Skeleton className={dense ? "size-7" : "size-10"} />
            <Skeleton className="h-4 flex-1" />
            <Skeleton className="h-3 w-16" />
          </div>
        ))}
      </div>
    );
  }

  return (
    <div
      role="status"
      aria-label={t("nav.library")}
      className="grid grid-cols-[repeat(auto-fill,minmax(9.5rem,1fr))] gap-5 px-gutter py-6"
    >
      {Array.from({ length: 12 }, (_, index) => (
        <div key={index} className="flex flex-col gap-2">
          <Skeleton className="aspect-[2/3] w-full" />
          <Skeleton className="h-4 w-3/4" />
          <Skeleton className="h-3 w-1/2" />
        </div>
      ))}
    </div>
  );
}

function EmptyLibrary() {
  const { t } = useTranslation();
  return (
    <EmptyState
      icon={Library}
      title={t("library.emptyTitle")}
      hint={t("library.emptyHint")}
      action={
        <div className="flex items-center justify-center gap-2">
          <AddTitleTrigger />
          <ImportFileTrigger />
        </div>
      }
    />
  );
}

export function LibraryPage() {
  const { t } = useTranslation();
  const navigate = useNavigate();
  const look = useLook();
  // Opening a title and coming back must land on the same shelf.
  const [view, setView] = useStoredState<LibraryView>("mylore.library.view", "shelf", localStorage);
  const [filters, setFilters] = useStoredState("mylore.library.filters", DEFAULT_FILTERS);
  const [sort, setSort] = useStoredState<LibrarySort>("mylore.library.sort", DEFAULT_SORT);
  const [groupBy, setGroupBy] = useStoredState<LibraryGroupBy>("mylore.library.groupBy", "none");
  const [selectMode, setSelectMode] = useState(false);
  const [selected, setSelected] = useState<ReadonlySet<string>>(new Set());

  // A selection must not survive a filter change: bulk actions would otherwise
  // hit rows the user can no longer see (code-review).
  const changeFilters = (next: LibraryFilters) => {
    setFilters(next);
    setSelected(new Set());
  };

  const queryArgs = filtersToArgs(filters, sort);
  const { data, isLoading, isError, refetch } = useMediaListQuery(queryArgs);
  const { data: facets } = useMediaFacetsQuery();

  if (isLoading) return <LibrarySkeleton view={view} />;

  if (isError) {
    return (
      <EmptyState
        icon={Library}
        title={t("library.errorTitle")}
        hint={t("library.errorHint")}
        action={
          <Button variant="secondary" onClick={() => void refetch()}>
            <RefreshCcw size={16} aria-hidden="true" />
            {t("library.retry")}
          </Button>
        }
      />
    );
  }

  const items = data ?? [];
  const hasActiveFilters = activeFilterCount(filters) > 0;
  if (items.length === 0 && !hasActiveFilters) return <EmptyLibrary />;

  const exitSelect = () => {
    setSelectMode(false);
    setSelected(new Set());
  };

  const toggleItem = (id: string) => {
    setSelected((previous) => {
      const next = new Set(previous);
      if (next.has(id)) {
        next.delete(id);
      } else {
        next.add(id);
      }
      return next;
    });
  };

  const toggleAll = () => {
    setSelected((previous) => {
      const allSelected = previous.size === items.length;
      if (allSelected) return new Set();
      return new Set(items.map((item) => item.id));
    });
  };

  const allSelected = items.length > 0 && selected.size === items.length;

  return (
    <section aria-label={t("nav.library")} className="flex h-full min-h-0 flex-col">
      <div className="flex shrink-0 flex-wrap items-center justify-between gap-3 px-gutter py-2">
        <div className="flex flex-wrap items-center gap-4">
          <span className="text-sm tabular-nums text-text-secondary">
            {selectMode
              ? t("library.selectionCount", { count: selected.size })
              : t("shell.status.counts", { count: items.length })}
          </span>
          <LibraryFilterBar
            filters={filters}
            sort={sort}
            groupBy={groupBy}
            facets={facets}
            onFiltersChange={changeFilters}
            onSortChange={setSort}
            onGroupByChange={setGroupBy}
          />
        </div>
        <div className="flex shrink-0 items-center gap-2">
          {selectMode ? (
            <>
              <Button variant="ghost" size="sm" onClick={toggleAll} aria-pressed={allSelected}>
                {allSelected ? t("library.clearSelection") : t("library.selectAll")}
              </Button>
              <Button
                variant="ghost"
                size="sm"
                onClick={exitSelect}
                aria-label={t("library.exitSelect")}
              >
                <X size={14} aria-hidden="true" />
                {t("library.exitSelect")}
              </Button>
            </>
          ) : (
            <>
              <Button
                variant="secondary"
                size="sm"
                onClick={() => setSelectMode(true)}
                aria-label={t("library.select")}
              >
                <CheckSquare size={14} aria-hidden="true" />
                {t("library.select")}
              </Button>
              <ImportFileTrigger />
              <AddTitleTrigger />
              <LibraryViewSwitcher view={view} onChange={setView} />
            </>
          )}
        </div>
      </div>
      {items.length === 0 ? (
        <EmptyState
          icon={SlidersHorizontal}
          title={t("library.noResultsTitle")}
          hint={t("library.noResultsHint")}
          action={
            <Button variant="secondary" onClick={() => changeFilters(DEFAULT_FILTERS)}>
              {t("library.filtersClear")}
            </Button>
          }
        />
      ) : (
        <>
          {view === "shelf" ? (
            <LibraryFlow
              items={items}
              scrollKey={JSON.stringify([filters, sort, groupBy])}
              groupBy={groupBy}
              coverScale={look.covers / 100}
              selectable={selectMode}
              selected={selected}
              onToggle={toggleItem}
            />
          ) : (
            <VirtualizedLibrary
              view={view}
              items={items}
              scrollKey={JSON.stringify([view, filters, sort, groupBy])}
              groupBy={groupBy}
              selectable={selectMode}
              selected={selected}
              onToggle={toggleItem}
            />
          )}
          {selectMode && selected.size > 0 ? (
            <BulkActionBar
              ids={[...selected]}
              filter={hasActiveFilters ? filters : null}
              matchingCount={items.length}
              onDone={exitSelect}
              onExport={() => navigate("/settings")}
            />
          ) : null}
        </>
      )}
    </section>
  );
}
