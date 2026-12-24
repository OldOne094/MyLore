import * as PopoverPrimitive from "@radix-ui/react-popover";
import type { ComponentPropsWithoutRef, ReactNode } from "react";
import { cn } from "@/lib/cn";

/* DESIGN_SYSTEM.md §6 — Popover (Radix): keyboard-openable, dir aware.
   Content sits on a raised surface with elevation-lg, and scrolls when the
   window is too short for it. */

export const Popover = PopoverPrimitive.Root;
export const PopoverTrigger = PopoverPrimitive.Trigger;
export const PopoverClose = PopoverPrimitive.Close;

export interface PopoverContentProps extends ComponentPropsWithoutRef<
  typeof PopoverPrimitive.Content
> {
  children: ReactNode;
}

export function PopoverContent({ className, children, ...props }: PopoverContentProps) {
  return (
    <PopoverPrimitive.Portal>
      <PopoverPrimitive.Content
        sideOffset={6}
        collisionPadding={8}
        className="anim-rise z-50 rounded-md border border-border-subtle bg-bg-raised shadow-lg"
        {...props}
      >
        {/* Its own box: scrolling the content itself would cut the arrow off. */}
        <div
          className={cn(
            "max-h-[var(--radix-popover-content-available-height)] overflow-y-auto rounded-[inherit] p-3",
            className,
          )}
        >
          {children}
        </div>
        <PopoverPrimitive.Arrow className="fill-bg-raised" />
      </PopoverPrimitive.Content>
    </PopoverPrimitive.Portal>
  );
}
