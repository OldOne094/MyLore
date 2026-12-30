import {
  AlertTriangle,
  ArrowUpRight,
  CheckCircle2,
  Compass,
  LoaderCircle,
  Search,
  SearchX,
} from "lucide-react";
import { useState, type FormEvent } from "react";
import { useTranslation } from "react-i18next";
import { Link, useNavigate, useSearchParams } from "react-router";
import { Badge, Button, EmptyState, Skeleton, useToast } from "@/components/ui";
import { MediaRow } from "@/features/library/MediaRow";
import { CONTENT_TYPES, unsupportedContentTypes } from "@/features/library/contentTypes";
import { useProvidersQuery } from "@/features/settings/providers";
import type { ExternalHit } from "@/api";
import { useDiscoverSearchQuery, useImportProvider } from "./api";
import { ExternalHitDetailDialog } from "./ExternalHitDetailDialog";

/* MISSION-059 — External search (Discover). Searches every enabled provider
   through the coordinator, groups hits by provider, and flags each hit as
   already-in-library / duplicate / new via the identity service. Local library
   matches for the same query are listed above the provider groups. */

const IDENTITY_VARIANT: Record<string, "accent" | "neutral" | "planned"> = {
  in_library: "accent",
  duplicate: "planned",
  new: "neutral",
};

function DiscoverSkeleton() {
  return (
    <div
      role="status"
      aria-busy="true"
      className="grid gap-4 sm:grid-cols-2 lg:grid-cols-3 xl:grid-cols-4"
    >
      {Array.from({ length: 8 }, (_, index) => (
        <div
          key={index}
          className="overflow-hidden rounded-lg border border-border-subtle bg-bg-surface shadow-sm"
        >
          <Skeleton className="aspect-[2/3] w-full rounded-none" />
          <div className="flex flex-col gap-2 p-3">
            <Skeleton className="h-4 w-4/5" />
            <Skeleton className="h-3 w-1/2" />
            <Skeleton className="h-8 w-full" />
          </div>
        </div>
      ))}
    </div>
  );
}

function IdentityBadge({ kind }: { kind: string }) {
  const { t } = useTranslation();
  const key =
    kind === "in_library"
      ? "discover.inLibrary"
      : kind === "duplicate"
        ? "discover.duplicate"
        : "discover.new";
  return (
    <Badge variant={IDENTITY_VARIANT[kind] ?? "neutral"} className="shadow-sm">
      {t(key)}
    </Badge>
  );
}

function ExternalHitCard({ hit }: { hit: ExternalHit }) {
  const { t } = useTranslation();
  const navigate = useNavigate();
  const toast = useToast();
  const importProvider = useImportProvider();
  const [detailOpen, setDetailOpen] = useState(false);

  const alreadyAdded = hit.identity.kind === "in_library";
  const onImport = () => {
    importProvider.mutate(
      { provider: hit.provider, providerId: hit.provider_id },
      {
        onSuccess: (view) => {
          if (view.created) {
            toast.success({ title: t("discover.importedToast", { title: view.title }) });
          } else if (view.identity_kind === "duplicate") {
            toast.info({ title: t("discover.importDuplicate", { title: view.title }) });
          } else {
            toast.info({ title: t("discover.importAlreadyAdded", { title: view.title }) });
          }
          navigate(`/library/${view.media_id}`);
        },
        onError: () => toast.error({ title: t("discover.importError", { title: hit.title }) }),
      },
    );
  };

  const title =
    alreadyAdded && hit.identity.media_id ? (
      <Link
        to={`/library/${hit.identity.media_id}`}
        className="flex items-start gap-1.5 text-text-primary transition-colors duration-150 ease-out hover:text-accent"
      >
        <span className="line-clamp-2">{hit.title}</span>
        <ArrowUpRight size={14} aria-hidden="true" className="mt-0.5 shrink-0" />
      </Link>
    ) : (
      <button
        type="button"
        onClick={() => setDetailOpen(true)}
        className="group/title flex w-full items-start gap-1.5 text-start text-text-primary transition-colors duration-150 ease-out hover:text-accent"
      >
        <span className="line-clamp-2">{hit.title}</span>
        <ArrowUpRight
          size={14}
          aria-hidden="true"
          className="mt-0.5 shrink-0 text-text-tertiary transition-colors group-hover:text-accent group-hover/title:text-accent"
        />
      </button>
    );

  return (
    <article className="group flex h-full flex-col overflow-hidden rounded-lg border border-border-subtle bg-bg-surface shadow-sm transition-[border-color,box-shadow,translate] duration-150 ease-out hover:-translate-y-0.5 hover:border-accent/60 hover:shadow-md">
      <div className="relative aspect-[2/3] w-full overflow-hidden bg-bg-hover">
        {hit.cover_url ? (
          <img
            src={hit.cover_url}
            alt=""
            loading="lazy"
            className="cover-art size-full object-cover transition-transform duration-300 ease-out group-hover:scale-[1.04]"
          />
        ) : (
          <div className="flex size-full items-center justify-center bg-bg-hover text-text-tertiary">
            <Search size={30} aria-hidden="true" />
          </div>
        )}
        <span className="absolute start-2 top-2">
          <IdentityBadge kind={hit.identity.kind} />
        </span>
      </div>
      <div className="flex min-h-0 flex-1 flex-col gap-2 p-3">
        <h3 className="min-w-0 text-sm font-semibold leading-snug">{title}</h3>
        <div className="flex flex-wrap items-center gap-1.5 text-xs text-text-secondary">
          <Badge variant="neutral">{t(`contentType.${hit.content_type}`)}</Badge>
          {hit.release_year ? (
            <span className="shrink-0 font-medium tabular-nums text-text-secondary">
              {hit.release_year}
            </span>
          ) : null}
        </div>
        {hit.synopsis ? (
          <p className="line-clamp-3 text-xs leading-relaxed text-text-secondary">{hit.synopsis}</p>
        ) : null}
        <div className="mt-auto pt-1">
          {!alreadyAdded ? (
            <Button
              size="sm"
              variant="secondary"
              onClick={onImport}
              disabled={importProvider.isPending}
              className="w-full"
            >
              {importProvider.isPending ? t("discover.importing") : t("discover.import")}
            </Button>
          ) : (
            <span className="flex justify-end text-accent" aria-hidden="true">
              <CheckCircle2 size={16} />
            </span>
          )}
        </div>
      </div>
      {detailOpen ? (
        <ExternalHitDetailDialog
          hit={hit}
          open={detailOpen}
          onClose={() => setDetailOpen(false)}
          onImport={onImport}
          importing={importProvider.isPending}
        />
      ) : null}
    </article>
  );
}

export function DiscoverPage() {
  const { t } = useTranslation();
  // In the address, so coming back from a title finds the same results.
  const [searchParams, setSearchParams] = useSearchParams();
  const trimmed = (searchParams.get("q") ?? "").trim();
  const contentType = searchParams.get("type");
  const show = (q: string, type: string | null) =>
    setSearchParams({ ...(q ? { q } : {}), ...(type ? { type } : {}) });

  const { data, isLoading, isError, refetch } = useDiscoverSearchQuery(trimmed, contentType);
  // Data-driven "no provider serves this type" notice (MISSION-145): derived
  // from the enabled providers' declared content types, never a hardcoded set.
  const providers = useProvidersQuery();
  const unsupported = unsupportedContentTypes(providers.data ?? []);

  function submit(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    show(String(new FormData(event.currentTarget).get("q")).trim(), contentType);
  }

  return (
    <section aria-label={t("nav.discover")} className="flex h-full min-h-0 flex-col">
      <div className="shrink-0 border-b border-border-subtle bg-bg-surface/70 px-gutter py-4">
        <form
          role="search"
          onSubmit={submit}
          aria-label={t("discover.inputLabel")}
          className="mx-auto flex w-full max-w-5xl flex-col gap-2"
        >
          <div className="flex flex-col gap-2 sm:flex-row sm:items-center">
            <div className="relative min-w-0 flex-1">
              <Search
                size={18}
                aria-hidden="true"
                className="pointer-events-none absolute inset-y-0 start-3 my-auto text-text-tertiary"
              />
              <input
                id="discover-query"
                type="search"
                name="q"
                key={trimmed}
                defaultValue={trimmed}
                placeholder={t("discover.placeholder")}
                aria-label={t("discover.inputLabel")}
                className="h-11 w-full rounded-lg border border-border-subtle bg-bg-surface ps-10 pe-3 text-base text-text-primary shadow-sm placeholder:text-text-tertiary transition-[border-color,box-shadow] duration-150 ease-out hover:border-border-strong focus-visible:border-accent focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-accent/30"
              />
            </div>
            <div className="flex shrink-0 items-center gap-2">
              <select
                id="discover-type"
                aria-label={t("discover.typeLabel")}
                value={contentType ?? ""}
                onChange={(event) => show(trimmed, event.target.value || null)}
                className="h-11 min-w-[9rem] rounded-lg border border-border-subtle bg-bg-surface px-3 text-sm font-medium text-text-primary shadow-sm transition-[border-color,box-shadow] duration-150 ease-out hover:border-border-strong focus-visible:border-accent focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-accent/30"
              >
                <option value="">{t("discover.allTypes")}</option>
                {CONTENT_TYPES.map((type) => (
                  <option key={type} value={type}>
                    {t(`contentType.${type}`)}
                  </option>
                ))}
              </select>
              <Button
                type="submit"
                size="md"
                className="h-11 shrink-0 px-5 font-semibold shadow-sm"
              >
                <Search size={16} aria-hidden="true" />
                {t("discover.searchButton")}
              </Button>
            </div>
          </div>
          <p className="text-xs font-medium text-text-secondary">{t("discover.inputHint")}</p>
        </form>
      </div>

      <div className="min-h-0 flex-1 overflow-y-auto px-gutter py-5">
        {trimmed === "" ? (
          <EmptyState
            icon={Compass}
            title={t("discover.initialTitle")}
            hint={t("discover.initialHint")}
          />
        ) : null}

        {trimmed !== "" && isLoading ? (
          <div className="mx-auto w-full max-w-6xl space-y-4">
            <p
              role="status"
              aria-live="polite"
              className="flex items-center gap-2 text-sm font-medium text-text-secondary"
            >
              <LoaderCircle size={16} aria-hidden="true" className="animate-spin text-accent" />
              {t("discover.searching")}
            </p>
            <DiscoverSkeleton />
          </div>
        ) : null}

        {trimmed !== "" && isError ? (
          <EmptyState
            icon={SearchX}
            title={t("discover.errorTitle")}
            hint={t("discover.errorHint")}
            action={
              <Button variant="secondary" onClick={() => void refetch()}>
                {t("discover.retry")}
              </Button>
            }
          />
        ) : null}

        {trimmed !== "" && data ? (
          <div className="mx-auto w-full max-w-6xl space-y-8">
            <p className="text-sm font-medium text-text-secondary">
              {t("discover.resultsCount", {
                count: data.local.length + data.groups.reduce((n, g) => n + g.hits.length, 0),
                query: trimmed,
              })}
            </p>

            {data.local.length > 0 ? (
              <section aria-label={t("discover.localSection")}>
                <div className="mb-3 flex items-center gap-2">
                  <h2 className="text-base font-semibold text-text-primary">
                    {t("discover.localSection")}
                  </h2>
                  <span className="rounded-full bg-bg-hover px-2 py-0.5 text-xs font-semibold tabular-nums text-text-secondary">
                    {data.local.length}
                  </span>
                </div>
                <div className="space-y-2 overflow-hidden rounded-lg border border-border-subtle bg-bg-surface p-2 shadow-sm">
                  {data.local.map((item) => (
                    <MediaRow key={item.id} item={item} />
                  ))}
                </div>
              </section>
            ) : null}

            {data.groups.map((group) => (
              <section key={group.provider} aria-label={group.name}>
                <div className="mb-3 flex items-center gap-2">
                  <h2 className="text-base font-semibold text-text-primary">{group.name}</h2>
                  <span className="rounded-full bg-bg-hover px-2 py-0.5 text-xs font-semibold tabular-nums text-text-secondary">
                    {group.hits.length}
                  </span>
                </div>
                <div className="grid gap-4 sm:grid-cols-2 lg:grid-cols-3 xl:grid-cols-4">
                  {group.hits.map((hit) => (
                    <ExternalHitCard key={`${hit.provider}-${hit.provider_id}`} hit={hit} />
                  ))}
                </div>
              </section>
            ))}

            {data.groups.length === 0 && data.local.length === 0 ? (
              contentType && unsupported.has(contentType) ? (
                <EmptyState
                  icon={SearchX}
                  title={t("discover.unsupportedTitle")}
                  hint={t("discover.unsupportedHint", { type: t(`contentType.${contentType}`) })}
                />
              ) : (
                <EmptyState
                  icon={SearchX}
                  title={t("discover.noResultsTitle")}
                  hint={t("discover.noResultsHint")}
                />
              )
            ) : null}

            {data.failures.length > 0 ? (
              <section
                aria-label={t("discover.failuresTitle")}
                className="rounded-lg border border-warn/40 bg-warn/10 p-4"
              >
                <h2 className="flex items-center gap-2 text-sm font-semibold text-text-primary">
                  <AlertTriangle size={15} aria-hidden="true" className="text-warn" />
                  {t("discover.failuresTitle")}
                </h2>
                <ul className="mt-2 space-y-1.5 text-sm text-text-secondary">
                  {data.failures.map((failure) => (
                    <li key={failure.provider} className="flex flex-wrap items-baseline gap-x-2">
                      <span className="font-medium text-text-primary">
                        {t("discover.providerError", { provider: failure.provider })}
                      </span>
                      {failure.message ? (
                        <span className="text-xs text-text-secondary">{failure.message}</span>
                      ) : null}
                    </li>
                  ))}
                </ul>
              </section>
            ) : null}
          </div>
        ) : null}
      </div>
    </section>
  );
}
