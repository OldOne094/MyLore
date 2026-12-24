import { useContext } from "react";
import { DEFAULT_LOOK, type Look } from "./look";
import { PreferencesContext, type PreferencesContextValue } from "./PreferencesContext";

/** Access the persisted preferences + updaters from within a PreferencesProvider. */
export function usePreferences(): PreferencesContextValue {
  const ctx = useContext(PreferencesContext);
  if (!ctx) throw new Error("usePreferences must be used within a PreferencesProvider");
  return ctx;
}

/** The look alone; the default one where no provider is mounted. */
export function useLook(): Look {
  return useContext(PreferencesContext)?.preferences.look ?? DEFAULT_LOOK;
}
