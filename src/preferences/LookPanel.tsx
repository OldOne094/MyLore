import type { ReactNode } from "react";
import { RotateCcw } from "lucide-react";
import { useTranslation } from "react-i18next";
import { Button, Segmented, Switch } from "@/components/ui";
import { DEFAULT_LOOK, HOME_SHELVES, LOOK_PRESETS, LOOK_RANGES, type Look } from "./look";
import { usePreferences } from "./usePreferences";

/* The look controls. Everything applies while it is dragged, on the page the
   user is standing on. Shown from the top bar and in Settings. */

function Slider({
  label,
  value,
  min,
  max,
  unit,
  onChange,
  className,
}: {
  label: string;
  value: number;
  min: number;
  max: number;
  unit: string;
  onChange: (value: number) => void;
  className?: string;
}) {
  return (
    <label className="flex flex-col gap-1.5 text-sm">
      <span className="flex justify-between font-medium text-text-primary">
        {label}
        <span className="tabular-nums text-text-secondary">
          {value}
          {unit}
        </span>
      </span>
      <input
        type="range"
        min={min}
        max={max}
        value={value}
        onChange={(event) => onChange(Number(event.target.value))}
        className={`h-5 w-full cursor-pointer accent-accent ${className ?? ""}`}
      />
    </label>
  );
}

function Row({ label, children }: { label: string; children: ReactNode }) {
  return (
    <div className="flex items-center justify-between gap-4 text-sm text-text-primary">
      {label}
      {children}
    </div>
  );
}

export function LookPanel() {
  const { t } = useTranslation();
  const { preferences, setLook } = usePreferences();
  const { look } = preferences;
  const set = (patch: Partial<Look>) => setLook({ ...look, ...patch });

  return (
    <div className="flex flex-col gap-5">
      <div className="grid grid-cols-3 gap-2">
        {(["cinema", "calm", "flat"] as const).map((preset) => (
          <Button key={preset} variant="secondary" onClick={() => set(LOOK_PRESETS[preset])}>
            {t(`look.preset_${preset}`)}
          </Button>
        ))}
      </div>
      <div className="flex flex-col gap-1.5">
        <p className="text-sm font-medium text-text-primary">{t("look.motion")}</p>
        <Segmented
          aria-label={t("look.motion")}
          value={look.motion}
          onChange={(motion) => set({ motion })}
          options={(["full", "calm", "off"] as const).map((value) => ({
            value,
            label: t(`look.motion_${value}`),
          }))}
        />
      </div>
      {(["depth", "covers", "corners", "art"] as const).map((field) => (
        <Slider
          key={field}
          label={t(`look.${field}`)}
          value={look[field]}
          min={LOOK_RANGES[field][0]}
          max={LOOK_RANGES[field][1]}
          unit={field === "corners" ? "px" : "%"}
          onChange={(value) => set({ [field]: value })}
        />
      ))}
      <div className="flex flex-col gap-3">
        <Row label={t("look.roomFromCover")}>
          <Switch
            aria-label={t("look.roomFromCover")}
            checked={look.hue === null}
            onCheckedChange={(on) => set({ hue: on ? null : 205 })}
          />
        </Row>
        {look.hue === null ? null : (
          <Slider
            label={t("look.hue")}
            value={look.hue}
            min={0}
            max={359}
            unit="°"
            onChange={(hue) => set({ hue })}
            className="hue-slider"
          />
        )}
      </div>
      <fieldset className="flex flex-col gap-3">
        <legend className="mb-2 text-sm font-medium text-text-primary">{t("look.shelves")}</legend>
        {HOME_SHELVES.map((shelf) => (
          <Row key={shelf} label={t(`dashboard.${shelf}`)}>
            <Switch
              aria-label={t(`dashboard.${shelf}`)}
              checked={!look.hiddenShelves.includes(shelf)}
              onCheckedChange={(on) =>
                set({
                  hiddenShelves: on
                    ? look.hiddenShelves.filter((hidden) => hidden !== shelf)
                    : [...look.hiddenShelves, shelf],
                })
              }
            />
          </Row>
        ))}
      </fieldset>
      <Button variant="ghost" className="self-start" onClick={() => setLook(DEFAULT_LOOK)}>
        <RotateCcw size={15} aria-hidden="true" />
        {t("look.reset")}
      </Button>
    </div>
  );
}
