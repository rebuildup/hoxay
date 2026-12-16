/*
 * In-app keyboard-shortcut help overlay (issue #1287) — the
 * herdr `help` keybind equivalent for the Electron shell. Lists the
 * effective app chords from `keybinds.ts`; ⌘/ (or Ctrl+/) opens it,
 * and the palette's "Keyboard shortcuts" action reaches the same
 * surface. Search input mirrors herdr's `/` filter.
 */

import { useEffect, useMemo, useState } from "react";
import {
  Command,
  CommandDialog,
  CommandDialogPopup,
  CommandFooter,
  CommandGroup,
  CommandGroupLabel,
  CommandInput,
  CommandItem,
  CommandList,
  CommandPanel,
  CommandShortcut,
} from "~/components/ui/overlays/command.tsx";
import { Kbd, KbdGroup } from "~/components/ui/fields/kbd.tsx";
import { helpRows, KEYBIND_GROUPS, type HelpRow } from "~/lib/keybinds.ts";

export function HelpOverlay({
  open,
  onOpenChange,
}: {
  open: boolean;
  onOpenChange: (open: boolean) => void;
}) {
  const [query, setQuery] = useState("");

  // Fresh query on every open, same rule as the command palette (#417).
  useEffect(() => {
    if (open) setQuery("");
  }, [open]);

  // Explicit Escape fallback like CommandMenu — the footer advertises
  // "Esc Close" and must not depend solely on the dialog primitive.
  useEffect(() => {
    if (!open) return;
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key === "Escape") onOpenChange(false);
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [open, onOpenChange]);

  const groups = useMemo(() => {
    const rows = helpRows("electron", query);
    return KEYBIND_GROUPS.map((g) => ({
      name: g.label,
      items: rows.filter((r: HelpRow) => r.group === g.id),
    })).filter((g) => g.items.length > 0);
  }, [query]);

  return (
    <CommandDialog open={open} onOpenChange={(o) => (o ? onOpenChange(true) : onOpenChange(false))}>
      <CommandDialogPopup
        aria-label="Keyboard shortcuts"
        data-command-palette="true"
        data-help-overlay="true"
      >
        <Command mode="none" value={query} onValueChange={setQuery}>
          <div className="relative">
            <CommandInput
              data-help-input="true"
              placeholder="Search shortcuts"
              value={query}
              onChange={(e) => setQuery(e.currentTarget.value)}
            />
          </div>
          <CommandPanel className="flex max-h-[min(28rem,70vh)] min-h-0 flex-col">
            <CommandList>
              {groups.map((group) => (
                <CommandGroup key={group.name}>
                  <CommandGroupLabel>{group.name}</CommandGroupLabel>
                  {group.items.map((entry) => (
                    <CommandItem key={entry.id} value={entry.id}>
                      <span className="min-w-0 flex-1 truncate">{entry.label}</span>
                      <CommandShortcut>{entry.chord}</CommandShortcut>
                    </CommandItem>
                  ))}
                </CommandGroup>
              ))}
              {groups.length === 0 ? (
                <p className="px-3 py-6 text-center text-xs text-muted-foreground">
                  No shortcuts match.
                </p>
              ) : null}
            </CommandList>
          </CommandPanel>
          <CommandFooter className="max-sm:flex-col max-sm:items-start">
            <div className="flex min-w-0 flex-wrap items-center gap-x-3 gap-y-1.5">
              <KbdGroup>
                <Kbd>Esc</Kbd>
                <span>Close</span>
              </KbdGroup>
            </div>
          </CommandFooter>
        </Command>
      </CommandDialogPopup>
    </CommandDialog>
  );
}
