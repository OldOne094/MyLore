import { useTranslation } from "react-i18next";
import { useMediaCountQuery } from "@/features/library/api";

/* DESIGN_SYSTEM.md — Status: counts and version at the foot of the main
   menu. The title count is live (MISSION-146); it refreshes whenever
   any library mutation invalidates the `media.list` query family. The version comes from the build (MISSION-099) — it used to
   be a hand-edited string that drifted from package.json. */

export function StatusBar() {
  const { t } = useTranslation();
  const { data } = useMediaCountQuery();
  // Guard against a not-yet-loaded / malformed value so the plural form never
  // sees a non-number.
  const count = typeof data === "number" ? data : 0;

  return (
    <footer className="flex shrink-0 items-center gap-x-5 px-2 text-sm text-text-secondary">
      <span className="tabular-nums">{t("shell.status.counts", { count })}</span>
      <span dir="ltr">v{__APP_VERSION__}</span>
    </footer>
  );
}
