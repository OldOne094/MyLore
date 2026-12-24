import { createContext } from "react";
import type { AppLanguage } from "@/i18n";
import type { ThemePreference } from "@/themes/theme";
import type { Look } from "./look";
import type { Preferences, UiDensity, AccentChoice } from "./types";

/* MISSION-034 — Context contract for reading and updating app preferences. */

export interface PreferencesContextValue {
  preferences: Preferences;
  setTheme: (preference: ThemePreference) => void;
  setAccent: (accent: AccentChoice) => void;
  setLanguage: (language: AppLanguage) => void;
  /** Global control density (MISSION-095). */
  setDensity: (density: UiDensity) => void;
  setLook: (look: Look) => void;
}

export const PreferencesContext = createContext<PreferencesContextValue | null>(null);
