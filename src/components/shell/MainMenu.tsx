import { useState, type CSSProperties } from "react";
import * as DialogPrimitive from "@radix-ui/react-dialog";
import { Menu, X } from "lucide-react";
import { NavLink } from "react-router";
import { useTranslation } from "react-i18next";
import { NAV_ITEMS } from "@/navigation";
import { useProfile } from "@/profile/ProfileContext";
import { Avatar } from "@/profile/Avatar";
import { cn } from "@/lib/cn";
import { useShortcuts } from "@/shortcuts/useShortcuts";
import { StatusBar } from "./StatusBar";

/* The main menu: every section in large type over the current title's art. The
   page steps back and turns aside while it is open (`.shell` in global.css). */

export function MainMenu() {
  const { t } = useTranslation();
  const { profile } = useProfile();
  const [open, setOpen] = useState(false);
  const name = profile.displayName || t("shell.brand");
  useShortcuts([
    {
      combo: "M",
      handler: () => {
        if (!document.querySelector("[role='dialog'][data-state='open']")) setOpen(true);
      },
    },
  ]);

  return (
    <DialogPrimitive.Root open={open} onOpenChange={setOpen}>
      <DialogPrimitive.Trigger
        aria-label={t("shell.menu")}
        className="menu-trigger -ms-2 flex shrink-0 items-center gap-3 rounded-full py-1 pe-3 ps-2 text-text-primary transition-colors duration-150 ease-out hover:bg-text-primary/10"
      >
        <Menu size={22} aria-hidden="true" />
        <Avatar displayName={name} color={profile.avatarColor} size={30} />
      </DialogPrimitive.Trigger>
      <DialogPrimitive.Portal>
        <DialogPrimitive.Content
          data-arrows
          aria-describedby={undefined}
          onOpenAutoFocus={(event) => {
            // Start on the section the user is in.
            const here = (event.currentTarget as HTMLElement).querySelector<HTMLElement>(
              "[aria-current='page']",
            );
            if (!here) return;
            event.preventDefault();
            here.focus();
          }}
          className="main-menu anim-overlay fixed inset-0 z-50 flex flex-col px-gutter pb-6 pt-4 outline-none"
        >
          <div className="flex items-center gap-3">
            <DialogPrimitive.Close
              aria-label={t("a11y.close")}
              className="-ms-2 flex size-10 items-center justify-center rounded-full text-text-primary transition-colors duration-150 ease-out hover:bg-text-primary/10"
            >
              <X size={24} aria-hidden="true" />
            </DialogPrimitive.Close>
            <DialogPrimitive.Title className="truncate font-title text-md font-bold text-text-primary">
              {name}
            </DialogPrimitive.Title>
          </div>
          <nav
            aria-label={t("shell.menu")}
            className="no-scrollbar my-auto grid grid-flow-col grid-rows-6 justify-start gap-x-[clamp(2rem,6vw,7rem)] overflow-auto p-2"
          >
            {NAV_ITEMS.map((item, index) => (
              <NavLink
                key={item.path}
                to={item.path}
                viewTransition
                style={{ "--i": index } as CSSProperties}
                onClick={() => setOpen(false)}
                className={({ isActive }) =>
                  cn(
                    "main-menu-item flex items-center gap-5 rounded-md px-2 py-[0.9vh] font-title font-bold",
                    isActive ? "text-accent" : "text-text-primary",
                  )
                }
              >
                <item.icon aria-hidden="true" className="size-[0.7em] shrink-0" />
                {t(`nav.${item.key}`)}
              </NavLink>
            ))}
          </nav>
          <StatusBar />
        </DialogPrimitive.Content>
      </DialogPrimitive.Portal>
    </DialogPrimitive.Root>
  );
}
