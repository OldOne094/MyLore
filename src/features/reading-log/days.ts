import type { ReadingHistory } from "@/api";

function localDate(date: Date): string {
  const pad = (value: number) => String(value).padStart(2, "0");
  return `${date.getFullYear()}-${pad(date.getMonth() + 1)}-${pad(date.getDate())}`;
}

/** The last `count` local days ending today, days without reading included. */
export function lastDays(
  days: ReadingHistory["days"],
  count: number,
  today = new Date(),
): { date: string; seconds: number }[] {
  const seconds = new Map(days.map((day) => [day.date, day.seconds]));
  return Array.from({ length: count }, (_, index) => {
    const date = localDate(
      new Date(today.getFullYear(), today.getMonth(), today.getDate() - (count - 1 - index)),
    );
    return { date, seconds: seconds.get(date) ?? 0 };
  });
}
