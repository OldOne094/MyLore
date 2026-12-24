import { useEffect, useState } from "react";

/** `useState` that survives leaving the page: for the session by default, or
    across launches with `localStorage`. */
export function useStoredState<T>(key: string, initial: T, storage: Storage = sessionStorage) {
  const [value, setValue] = useState<T>(() => {
    try {
      const stored = storage.getItem(key);
      return stored === null ? initial : (JSON.parse(stored) as T);
    } catch {
      return initial;
    }
  });
  useEffect(() => {
    try {
      storage.setItem(key, JSON.stringify(value));
    } catch {
      /* Storage unavailable: the value still holds for this visit. */
    }
  }, [key, value, storage]);
  return [value, setValue] as const;
}
