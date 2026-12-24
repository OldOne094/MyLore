import { useEffect, useRef, useState, useSyncExternalStore } from "react";
import type { FocusEvent, MouseEvent } from "react";
import { clothHue } from "@/themes/room";
import type { MediaDetail, MediaListItem } from "./api";

/* The spotlight: which title the user is looking at. A page picks it with
   `useSpotlight`, hands its art to `useRoomArt`, and the shell's Backdrop
   paints the window with it. */

export interface RoomArt {
  cover: string | null;
  banner: string | null;
  /** The hue of the plain cover drawn for a title without art. */
  cloth: number | null;
  /** The art is the page's subject, not just a tint behind it. */
  stage: boolean;
}

let art: RoomArt | null = null;
const listeners = new Set<() => void>();

function setArt(next: RoomArt | null) {
  art = next;
  listeners.forEach((listener) => listener());
}

function subscribe(listener: () => void) {
  listeners.add(listener);
  return () => listeners.delete(listener);
}

export function useRoomArtValue(): RoomArt | null {
  return useSyncExternalStore(subscribe, () => art);
}

/** Light the window with a title's art while the calling page is open.
    `undefined` means "not loaded yet" and leaves the room as it is. */
export function useRoomArt(
  source: Pick<MediaDetail, "title_main" | "cover_asset_id" | "banner_asset_id"> | null | undefined,
  stage: boolean,
) {
  const known = source !== undefined;
  const cover = source?.cover_asset_id ?? null;
  const banner = source?.banner_asset_id ?? null;
  const cloth = source && !cover && !banner ? clothHue(source.title_main) : null;
  useEffect(() => {
    if (known) {
      setArt(source ? { cover, banner, cloth, stage } : null);
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps -- its art is what counts, not the object.
  }, [known, source === null, cover, banner, cloth, stage]);
  useEffect(() => () => setArt(null), []);
}

/** Long enough that crossing a shelf with the mouse does not flash every title. */
const HOVER_DELAY_MS = 160;

function titleUnder(target: EventTarget): string | undefined {
  return (target as Element).closest<HTMLElement>("[data-media-id]")?.dataset.mediaId;
}

/** Track the title being looked at among `items`: keyboard focus moves it at
    once, the mouse after resting. Spread `bind` on the element around them. */
export function useSpotlight(items: MediaListItem[], hover = true) {
  const [litId, setLitId] = useState<string | null>(null);
  const timer = useRef<number | undefined>(undefined);
  useEffect(() => () => window.clearTimeout(timer.current), []);

  const lit = items.find((item) => item.id === litId) ?? items[0] ?? null;
  const bind = {
    onFocus: (event: FocusEvent) => {
      const id = titleUnder(event.target);
      if (id) setLitId(id);
    },
    onMouseOver: (event: MouseEvent) => {
      window.clearTimeout(timer.current);
      const id = hover ? titleUnder(event.target) : undefined;
      if (id) timer.current = window.setTimeout(() => setLitId(id), HOVER_DELAY_MS);
    },
    onMouseLeave: () => window.clearTimeout(timer.current),
  };
  return { lit, light: setLitId, bind };
}
