import { useEffect, useRef, type CSSProperties } from "react";
import { useTranslation } from "react-i18next";
import type { AssetView, ProgressSummary } from "@/api";
import { motionAllowed } from "@/preferences/look";
import { clothHue } from "@/themes/room";
import { CoverImage } from "./CoverImage";

/* The title as an object: a volume with a spine, page edges and a thickness
   that grows with its chapters; films, series and games get a slim case. It
   leans with the pointer, and opens on the next chapter's page when one is
   logged. Decorative: everything it shows is also said in text beside it. */

const CASES = new Set(["anime", "tv", "movie", "game"]);

/** Thickness as a share of the height. */
function bookThickness(contentType: string, total: number): number {
  if (CASES.has(contentType)) return 0.035;
  return 0.035 + 0.02 * Math.log10(Math.max(total, 1));
}

export function Book({
  title,
  contentType,
  cover,
  progress,
  page,
  viewTransitionName,
  className = "",
}: {
  title: string;
  contentType: string;
  cover?: AssetView | null;
  progress?: ProgressSummary | null;
  /** Printed on the page inside: the next chapter. */
  page?: string | null;
  viewTransitionName?: string;
  className?: string;
}) {
  const { i18n } = useTranslation();
  const front = useRef<HTMLDivElement>(null);
  const leaf = useRef<HTMLDivElement>(null);
  // Arabic books and manga are bound on the right.
  const right = i18n.dir() === "rtl" || contentType === "manga";
  const isCase = CASES.has(contentType);

  const completed = progress?.completed;
  const seen = useRef(completed);
  useEffect(() => {
    if (completed === undefined) return; // not loaded yet
    const forward = seen.current !== undefined && completed > seen.current;
    seen.current = completed;
    if (!forward || !motionAllowed() || !front.current?.animate) return;
    const turn = right ? 1 : -1;
    const at = (degrees: number) => `translateZ(var(--half)) rotateY(${turn * degrees}deg)`;
    front.current.animate(
      [
        { transform: at(0), easing: "cubic-bezier(.3,0,.2,1)" },
        { transform: at(150), offset: 0.35 },
        { transform: at(150), offset: 0.7, easing: "cubic-bezier(.5,0,.2,1)" },
        { transform: at(0) },
      ],
      { duration: 1700 },
    );
    leaf.current?.animate(
      [
        { transform: at(0), opacity: 1, offset: 0 },
        { transform: at(0), opacity: 1, offset: 0.3, easing: "cubic-bezier(.4,0,.3,1)" },
        { transform: at(146), opacity: 1, offset: 0.65 },
        { transform: at(146), opacity: 0, offset: 0.7 },
        { transform: at(0), opacity: 0, offset: 1 },
      ],
      { duration: 1700 },
    );
  }, [completed, right]);

  return (
    <div
      aria-hidden="true"
      data-tilt
      data-bound={right ? "right" : "left"}
      data-plain={cover?.status !== "cached"}
      className={`book ${className}`}
      style={
        {
          "--thick": bookThickness(contentType, progress?.total ?? 0).toFixed(3),
          "--cloth": clothHue(title),
          viewTransitionName,
        } as CSSProperties
      }
    >
      <div className="book-shadow" />
      <div className="book-body">
        <div className="book-back" />
        <div className="book-edge" data-case={isCase} />
        <div className="book-spine">
          <span dir="auto">{title}</span>
        </div>
        <div className="book-paper">{page}</div>
        {isCase ? null : <div ref={leaf} className="book-leaf" />}
        <div ref={front} className="book-front">
          <div className="book-inside" />
          <div className="book-cover">
            {cover?.status === "cached" ? null : <span className="cloth" />}
            <CoverImage
              asset={cover}
              contentType={contentType}
              alt=""
              iconSize={48}
              className="absolute inset-0 text-white/70"
            />
            {cover?.status === "cached" ? null : (
              <span dir="auto" className="book-title">
                {title}
              </span>
            )}
          </div>
        </div>
      </div>
    </div>
  );
}
