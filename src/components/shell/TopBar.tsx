import { useEffect, useState } from "react";
import { Search, Sparkles } from "lucide-react";
import { NavLink, useLocation, useNavigate, useSearchParams } from "react-router";
import { useTranslation } from "react-i18next";
import { NAV_ITEMS } from "@/navigation";
import { cn } from "@/lib/cn";
import { dateLocale } from "@/lib/format";
import { TaskCenter } from "@/features/tasks/TaskCenter";
import { Button, Popover, PopoverContent, PopoverTrigger } from "@/components/ui";
import { LookPanel } from "@/preferences/LookPanel";
import { MainMenu } from "./MainMenu";

/* DESIGN_SYSTEM.md — Top bar: the main menu, the sections used every day,
   library search, running tasks (MISSION-155) and the time. The
   search field navigates to /search?q= (MISSION-043); while on the search page
   it mirrors the URL query (it is remounted through `key` when that changes).
   Theme and language live in Settings. */

/** One press away; the rest live in the main menu. */
const EVERYDAY = new Set(["dashboard", "library", "discover", "collections", "stats"]);

function HeaderSearch({ urlQuery }: { urlQuery: string }) {
  const { t } = useTranslation();
  const navigate = useNavigate();
  const [draft, setDraft] = useState(urlQuery);

  return (
    <form
      role="search"
      className="flex h-10 w-60 min-w-[9.5rem] shrink items-center gap-2 rounded-full border border-border-subtle bg-bg-surface px-3.5 shadow-sm transition-[border-color,box-shadow,background-color] duration-150 ease-out focus-within:border-accent focus-within:ring-2 focus-within:ring-accent/30"
      onSubmit={(event) => {
        event.preventDefault();
        const trimmed = draft.trim();
        if (!trimmed) return;
        navigate({ pathname: "/search", search: `?q=${encodeURIComponent(trimmed)}` });
      }}
    >
      <Search size={16} aria-hidden="true" className="shrink-0 text-text-secondary" />
      <input
        type="search"
        value={draft}
        onChange={(event) => setDraft(event.target.value)}
        placeholder={t("search.placeholder")}
        aria-label={t("search.inputLabel")}
        className="min-w-0 flex-1 bg-transparent text-sm text-text-primary outline-none placeholder:text-text-tertiary [&::-webkit-search-cancel-button]:hidden"
      />
    </form>
  );
}

function Clock() {
  const { t } = useTranslation();
  const [now, setNow] = useState(() => new Date());
  useEffect(() => {
    const timer = window.setInterval(() => setNow(new Date()), 10_000);
    return () => window.clearInterval(timer);
  }, []);
  return (
    <time
      dateTime={now.toISOString()}
      title={t("shell.clock")}
      className="shrink-0 whitespace-nowrap font-title text-lg font-medium tabular-nums text-text-primary"
    >
      {now.toLocaleTimeString(dateLocale(), { hour: "numeric", minute: "2-digit" })}
    </time>
  );
}

function LookButton() {
  const { t } = useTranslation();
  return (
    <Popover>
      <PopoverTrigger asChild>
        <Button variant="ghost" size="sm" aria-label={t("look.title")} title={t("look.title")}>
          <Sparkles size={17} aria-hidden="true" />
        </Button>
      </PopoverTrigger>
      <PopoverContent align="end" className="w-80 p-5">
        <LookPanel />
      </PopoverContent>
    </Popover>
  );
}

export function TopBar() {
  const { t } = useTranslation();
  const { pathname } = useLocation();
  const [searchParams] = useSearchParams();
  const urlQuery = pathname === "/search" ? (searchParams.get("q") ?? "") : "";
  // Pages about one title, collection or group carry their own heading.
  const current = NAV_ITEMS.find((item) => item.path === pathname);
  // A sixth name in the bar needs a wider window before the other five fit.
  const everydayFrom = current && !EVERYDAY.has(current.key) ? "min-[1100px]:block" : "lg:block";

  return (
    <header className="relative flex h-16 shrink-0 items-center gap-4 px-gutter">
      <MainMenu />
      {current ? <h1 className="sr-only">{t(`nav.${current.key}`)}</h1> : null}
      {/* Never narrower than its names: the search field gives way instead. */}
      <nav aria-label={t("a11y.navTitle")} className="flex shrink-0 items-center gap-4 xl:gap-6">
        {NAV_ITEMS.filter((item) => EVERYDAY.has(item.key) || item === current).map((item) => (
          <NavLink
            key={item.path}
            to={item.path}
            viewTransition
            className={({ isActive }) =>
              cn(
                "whitespace-nowrap rounded-sm py-1 font-title transition-colors duration-150 ease-out",
                isActive
                  ? "text-md font-bold text-text-primary"
                  : "hidden text-base font-medium text-text-secondary hover:text-text-primary",
                !isActive && everydayFrom,
              )
            }
          >
            {t(`nav.${item.key}`)}
          </NavLink>
        ))}
      </nav>
      <span className="flex-1" />
      <LookButton />
      <TaskCenter />
      <HeaderSearch key={urlQuery} urlQuery={urlQuery} />
      <Clock />
    </header>
  );
}
