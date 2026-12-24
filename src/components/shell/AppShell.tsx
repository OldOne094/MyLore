import { Outlet, useNavigate } from "react-router";
import { Backdrop } from "./Backdrop";
import { TopBar } from "./TopBar";
import { usePointerDepth } from "./usePointerDepth";
import { SkipLink } from "./SkipLink";
import { ShortcutsDialog } from "./ShortcutsDialog";
import { CommandPalette } from "@/features/command-palette/CommandPalette";
import { GlobalAddMedia } from "@/features/library/GlobalAddMedia";
import { QuickCapture } from "@/features/library/QuickCapture";
import { ReadingLogSync } from "@/features/reading-log/ReadingLogSync";
import { useSpatialNavigation } from "@/shortcuts/spatial";
import { useShortcuts } from "@/shortcuts/useShortcuts";

/* App shell (MISSION-032): the title's art behind everything, and the
   routed page under a light top bar that opens the main menu. Layout uses logical flow so it
   mirrors in RTL for Arabic. The skip link (MISSION-037) is the first tab stop
   and targets the content landmark. MISSION-090 mounts the global overlays:
   palette, quick capture, add-title dialog (Mod+N), the shortcuts help ("?"). */

function toggleFullscreen() {
  if (document.fullscreenElement) void document.exitFullscreen();
  else void document.documentElement.requestFullscreen?.().catch(() => undefined);
}

export function AppShell() {
  const navigate = useNavigate();
  useSpatialNavigation();
  usePointerDepth();
  useShortcuts([
    {
      combo: "Backspace",
      handler: () => {
        // `idx` is the router's own depth: never step out of the app.
        const depth = (window.history.state as { idx?: number } | null)?.idx ?? 0;
        if (depth > 0) navigate(-1);
      },
    },
    { combo: "F11", handler: toggleFullscreen, allowWhileTyping: true },
  ]);

  return (
    <>
      <SkipLink />
      <div className="shell relative flex h-screen flex-col overflow-hidden text-text-primary">
        <Backdrop />
        <TopBar />
        <main
          id="main-content"
          tabIndex={-1}
          className="relative min-h-0 flex-1 overflow-auto outline-none"
        >
          <Outlet />
        </main>
        <CommandPalette />
        <QuickCapture />
        <GlobalAddMedia />
        <ShortcutsDialog />
        <ReadingLogSync />
      </div>
    </>
  );
}
