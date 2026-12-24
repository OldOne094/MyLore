import type { TFunction } from "i18next";
import i18n from "@/i18n";

/** The app language, not the system's; digits match the rest of the interface. */
export function dateLocale(): string {
  return i18n.language === "ar" ? "ar-u-nu-latn" : i18n.language;
}

export function formatDate(
  iso: string,
  options: Intl.DateTimeFormatOptions = { year: "numeric", month: "long", day: "numeric" },
): string {
  const date = new Date(iso);
  return Number.isNaN(date.getTime()) ? iso : date.toLocaleDateString(dateLocale(), options);
}

export function formatDuration(seconds: number, t: TFunction): string {
  const total = seconds > 0 ? Math.max(1, Math.round(seconds / 60)) : 0;
  const hours = Math.floor(total / 60);
  const minutes = total % 60;
  return hours > 0
    ? t("readingLog.hoursMinutes", { hours, minutes })
    : t("readingLog.minutes", { minutes });
}
