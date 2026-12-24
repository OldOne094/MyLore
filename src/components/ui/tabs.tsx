import {
  createContext,
  useContext,
  useId,
  useState,
  type KeyboardEvent,
  type ReactNode,
} from "react";
import { cn } from "@/lib/cn";

/* DESIGN_SYSTEM.md §6 — Tabs: detail page sections. Framework-free tablist with
   full keyboard nav (←/→ move, Home/End, Enter/Space activates) and
   `aria-selected`/`role=tabpanel` semantics. */

interface TabsContextValue {
  value: string;
  onSelect: (value: string) => void;
  baseId: string;
}

const TabsContext = createContext<TabsContextValue | null>(null);

function useTabsContext() {
  const ctx = useContext(TabsContext);
  if (!ctx) throw new Error("Tabs components must be used inside <Tabs>");
  return ctx;
}

export interface TabsProps {
  value: string;
  onValueChange: (value: string) => void;
  children: ReactNode;
  className?: string;
}

export function Tabs({ value, onValueChange, children, className }: TabsProps) {
  const baseId = useId();
  return (
    <TabsContext.Provider value={{ value, onSelect: onValueChange, baseId }}>
      <div className={cn("flex flex-col", className)}>{children}</div>
    </TabsContext.Provider>
  );
}

export interface TabsListProps {
  children: ReactNode;
  ariaLabel?: string;
  className?: string;
}

export function TabsList({ children, ariaLabel, className }: TabsListProps) {
  const { baseId } = useTabsContext();

  const moveFocus = (list: HTMLElement, delta: number) => {
    const buttons = Array.from(list.querySelectorAll<HTMLButtonElement>("[role='tab']"));
    const from = buttons.findIndex((button) => button === document.activeElement);
    buttons[(from + delta + buttons.length) % buttons.length]?.focus();
  };

  const onKeyDown = (event: KeyboardEvent<HTMLDivElement>) => {
    const list = event.currentTarget;
    // Horizontal tab navigation follows the reading direction: in RTL the
    // arrows invert.
    const rtl = document.documentElement.dir === "rtl";
    switch (event.key) {
      case "ArrowRight":
        event.preventDefault();
        moveFocus(list, rtl ? -1 : 1);
        break;
      case "ArrowLeft":
        event.preventDefault();
        moveFocus(list, rtl ? 1 : -1);
        break;
      case "Home":
        event.preventDefault();
        list.querySelector<HTMLButtonElement>("[role='tab']")?.focus();
        break;
      case "End": {
        event.preventDefault();
        const buttons = list.querySelectorAll<HTMLButtonElement>("[role='tab']");
        buttons[buttons.length - 1]?.focus();
        break;
      }
    }
  };

  return (
    <div
      id={baseId}
      role="tablist"
      aria-label={ariaLabel}
      onKeyDown={onKeyDown}
      className={cn("flex flex-wrap gap-1 border-b border-border-subtle", className)}
    >
      {children}
    </div>
  );
}

export interface TabsTriggerProps {
  value: string;
  children: ReactNode;
}

export function TabsTrigger({ value, children }: TabsTriggerProps) {
  const { value: current, onSelect, baseId } = useTabsContext();
  const active = current === value;
  return (
    <button
      type="button"
      role="tab"
      id={`${baseId}-tab-${value}`}
      aria-selected={active}
      aria-controls={`${baseId}-panel-${value}`}
      tabIndex={active ? 0 : -1}
      onClick={() => onSelect(value)}
      className={cn(
        "-mb-px select-none border-b-2 px-3 py-2 text-sm font-medium transition-colors duration-150 ease-out",
        active
          ? "border-accent text-accent"
          : "border-transparent text-text-secondary hover:border-border-strong hover:text-text-primary",
      )}
    >
      {children}
    </button>
  );
}

export interface TabsContentProps {
  value: string;
  children: ReactNode;
  className?: string;
  /** Once opened, only hide it when another tab is chosen — for a panel that
      holds something the user is still typing. */
  keepMounted?: boolean;
}

export function TabsContent({ value, children, className, keepMounted }: TabsContentProps) {
  const { value: current, baseId } = useTabsContext();
  const active = current === value;
  const [opened, setOpened] = useState(active);
  if (active && !opened) setOpened(true);
  if (!active && !(keepMounted && opened)) return null;
  return (
    <div
      role="tabpanel"
      hidden={!active}
      id={`${baseId}-panel-${value}`}
      aria-labelledby={`${baseId}-tab-${value}`}
      className={cn("flex flex-col", className)}
    >
      {children}
    </div>
  );
}
