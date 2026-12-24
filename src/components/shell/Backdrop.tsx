import { useEffect, useState } from "react";
import { convertFileSrc } from "@tauri-apps/api/core";
import type { AssetView } from "@/api";
import { useAssetViews } from "@/features/library/api";
import { useRoomArtValue } from "@/features/library/spotlight";
import { useLook } from "@/preferences/usePreferences";
import { roomColorOf, roomTokens, type RoomColor } from "@/themes/room";
import { useTheme } from "@/themes/useTheme";

/* The window behind every page: the background of the title in the spotlight, or
   the light of its cover when it has none, and the colour that gives the room. Purely decorative. */

const SAMPLE = 24;

function localSrc(asset: AssetView | undefined): string | null {
  return asset?.status === "cached" && asset.local_path ? convertFileSrc(asset.local_path) : null;
}

function sampleColor(image: HTMLImageElement): RoomColor | null {
  try {
    const canvas = document.createElement("canvas");
    canvas.width = SAMPLE;
    canvas.height = SAMPLE;
    const context = canvas.getContext("2d", { willReadFrequently: true });
    if (!context) return null;
    context.drawImage(image, 0, 0, SAMPLE, SAMPLE);
    return roomColorOf(context.getImageData(0, 0, SAMPLE, SAMPLE).data);
  } catch {
    return null; // a tainted canvas keeps the default room
  }
}

export function Backdrop() {
  const { theme } = useTheme();
  const art = useRoomArtValue();
  const ids = [art?.banner, art?.cover].filter((id) => id != null);
  const { data } = useAssetViews(ids);
  const banner = localSrc(data?.find((asset) => asset.id === art?.banner));
  const cover = localSrc(data?.find((asset) => asset.id === art?.cover));
  const src = banner ?? cover;

  // The previous picture stays underneath while the next one fades in.
  const [layers, setLayers] = useState<{ src: string; wide: boolean }[]>([]);
  if (src && layers[layers.length - 1]?.src !== src) {
    const wide = src === banner;
    setLayers([...layers.filter((layer) => layer.src !== src).slice(-1), { src, wide }]);
  }

  const [color, setColor] = useState<{ src: string; room: RoomColor | null } | null>(null);
  const cloth = art?.cloth ?? null;
  const sampled = src && color?.src === src ? color.room : undefined;
  const { hue } = useLook();
  useEffect(() => {
    // Still loading the next picture: hold the current room.
    if (hue === null && src && sampled === undefined) return;
    const root = document.documentElement.style;
    const plain = cloth === null ? null : { hue: cloth, saturation: 0.35 };
    const shown = hue === null ? (sampled ?? plain) : { hue, saturation: 0.4 };
    const tokens = roomTokens(shown ?? { hue: 0, saturation: 0 }, theme);
    for (const [name, value] of Object.entries(tokens)) {
      if (shown) root.setProperty(name, value);
      else root.removeProperty(name);
    }
  }, [src, sampled, cloth, theme, hue]);

  return (
    <div aria-hidden="true" className="backdrop" data-dim={!art?.stage}>
      <div data-tilt className="backdrop-art" data-on={src !== null}>
        {layers.map(({ src: layer, wide }) => (
          <div key={layer} className="backdrop-layer">
            <img
              src={layer}
              alt=""
              crossOrigin="anonymous"
              className="backdrop-light"
              onLoad={(event) => setColor({ src: layer, room: sampleColor(event.currentTarget) })}
              onError={() => setColor({ src: layer, room: null })}
            />
            {wide ? <img src={layer} alt="" className="backdrop-wide" /> : null}
          </div>
        ))}
      </div>
    </div>
  );
}
