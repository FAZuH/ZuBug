// The phone's navigation: a button in the top bar that opens the views in a
// drawer. From the lg breakpoint up the sidebar takes its place.
import * as DialogPrimitive from "@radix-ui/react-dialog";
import { useCallback, useEffect, useRef, useState, type ReactNode } from "react";

import { CloseIcon, MenuIcon } from "@/components/icons";
import { Button, buttonVariants } from "@/components/ui/button";
import { DialogOverlay, DialogPortal } from "@/components/ui/dialog";
import { dismissHistoryMarker, hasHistoryMarker, pushHistoryMarker } from "@/lib/router";
import { useMedia } from "@/lib/use-media";
import { cn } from "@/lib/utils";

interface NavDrawerProps {
  /** The page on screen: the drawer closes when it changes, also on Back. */
  path: string;
  /** Call `close` when a view is chosen, also the current one. */
  children: (close: () => void) => ReactNode;
}

export function NavDrawer({ path, children }: NavDrawerProps) {
  const [open, setOpen] = useState(false);
  const openRef = useRef(false);
  const button = useRef<HTMLButtonElement>(null);
  const wide = useMedia("(min-width: 1024px)");

  const show = useCallback(() => {
    openRef.current = true;
    pushHistoryMarker();
    setOpen(true);
  }, []);

  const hide = useCallback(() => {
    openRef.current = false;
    setOpen(false);
    // Let a link tap's navigate() replace the marker before deciding to go back.
    queueMicrotask(() => {
      if (!openRef.current) dismissHistoryMarker();
    });
  }, []);

  useEffect(() => {
    if (openRef.current) hide();
  }, [path, wide, hide]);

  useEffect(() => {
    if (!open) return;
    const onPop = () => {
      if (hasHistoryMarker()) return;
      openRef.current = false;
      setOpen(false);
    };
    window.addEventListener("popstate", onPop);
    return () => window.removeEventListener("popstate", onPop);
  }, [open]);

  return (
    <DialogPrimitive.Root open={open} onOpenChange={(next) => (next ? show() : hide())}>
      {/* A plain button: Button drops a ref, and the focus has to come back here. */}
      <DialogPrimitive.Trigger
        ref={button}
        className={cn(buttonVariants({ variant: "outline", size: "icon" }), "size-11 shrink-0")}
        aria-label="Menu"
      >
        <MenuIcon className="size-5" />
      </DialogPrimitive.Trigger>
      <DialogPortal>
        <DialogOverlay className="lg:hidden" />
        <DialogPrimitive.Content
          aria-describedby={undefined}
          // A new page moves the focus to its title, one frame after it is drawn.
          // The button gets it back after that.
          onCloseAutoFocus={(e) => {
            e.preventDefault();
            requestAnimationFrame(() => button.current?.focus({ preventScroll: true }));
          }}
          className="data-[state=open]:animate-in data-[state=closed]:animate-out data-[state=closed]:slide-out-to-left data-[state=open]:slide-in-from-left fixed inset-y-0 left-0 z-50 flex w-72 max-w-[85vw] flex-col overflow-y-auto overscroll-contain border-r border-border bg-zinc-950 pb-[env(safe-area-inset-bottom)] duration-200 lg:hidden"
        >
          <div className="flex items-center justify-between gap-3 py-3 pr-3 pl-4">
            <DialogPrimitive.Title className="font-pixel text-[22px] leading-[28px]">Menu</DialogPrimitive.Title>
            <DialogPrimitive.Close asChild>
              <Button type="button" variant="ghost" size="icon" className="size-11" aria-label="Close menu">
                <CloseIcon className="size-5" />
              </Button>
            </DialogPrimitive.Close>
          </div>
          {children(hide)}
        </DialogPrimitive.Content>
      </DialogPortal>
    </DialogPrimitive.Root>
  );
}
