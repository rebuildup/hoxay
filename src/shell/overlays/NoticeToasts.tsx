/*
 * Notice toasts (issue #113, reworked for #428): transient notification
 * cards rendered through the shared T3 toast primitive
 * (src/components/ui/feedback/toast.tsx over Base UI Toast). Placement comes from
 * Settings → Notifications (src/lib/prefs/settings.ts, persisted, default
 * top-right) and applies live; top positions clear the reserved
 * titlebar/WCO area via --workspace-topbar-height. The notices store
 * (src/shell/notifications/notices.ts) stays the semantic source — attention.ts
 * pushes, this surface only renders.
 */
import { useEffect, useRef, useSyncExternalStore } from "react";
import {
  ArrowRightIcon,
  ArrowUpRightIcon,
  RotateCcwIcon,
} from "lucide-react";

import {
  ToastProvider,
  type ToastPosition,
} from "~/components/ui/feedback/toast.tsx";
import {
  getNotificationsSettings,
  onNotificationsSettingsChange,
} from "~/lib/prefs/settings.ts";
import { MAX_NOTICES, pushNotice, type NoticeKind } from "../notifications/notices.ts";

function useNotificationPosition(): ToastPosition {
  return useSyncExternalStore(
    onNotificationsSettingsChange,
    () => getNotificationsSettings().position,
    () => getNotificationsSettings().position,
  );
}

export function NoticeToasts() {
  const position = useNotificationPosition();
  return (
    // timeout=0: the per-toast visible-time auto-dismiss inside the
    // primitive owns dismissal so hidden/unfocused/hovered toasts wait.
    <ToastProvider position={position} timeout={0} limit={MAX_NOTICES}>
      {null}
    </ToastProvider>
  );
}

/** One seeded notice for `NoticesFixture` (story manifests, #939). */
export interface NoticeFixtureItem {
  kind?: NoticeKind;
  status?: string;
  agent?: string;
  title: string;
  body?: string;
  context?: string;
  actionLabel?: string;
  /** `NoticeAction.icon` key — defaults to `arrow-up-right` ("Open"). */
  actionIcon?: "arrow-up-right" | "arrow-right" | "rotate-ccw";
  /** `ageMs` back-dates `createdAt` so the meta age line is deterministic. */
  ageMs?: number;
}

const ACTION_ICONS = {
  "arrow-up-right": ArrowUpRightIcon,
  "arrow-right": ArrowRightIcon,
  "rotate-ccw": RotateCcwIcon,
} as const;

/**
 * Story-fixture mount: pushes prop-driven notices through the real
 * `pushNotice` → `toastManager` path inside the shared provider, so
 * manifests exercise the same `toastTypeFor`/payload mapping
 * `attention.ts` and the shell surfaces use. Not used by the product
 * shell — `NoticeToasts` owns live pushes.
 */
export function NoticesFixture({
  notices,
  position = "top-right",
}: {
  notices: NoticeFixtureItem[];
  position?: ToastPosition;
}) {
  const pushed = useRef(false);
  useEffect(() => {
    if (pushed.current) return;
    pushed.current = true;
    for (const n of notices) {
      pushNotice(
        {
          kind: n.kind ?? "info",
          ...(n.status !== undefined ? { status: n.status } : {}),
          ...(n.agent !== undefined ? { agent: n.agent } : {}),
          title: n.title,
          ...(n.body !== undefined ? { body: n.body } : {}),
          ...(n.context !== undefined ? { context: n.context } : {}),
          ...(n.actionLabel !== undefined
            ? {
                action: {
                  label: n.actionLabel,
                  icon: ACTION_ICONS[n.actionIcon ?? "arrow-up-right"],
                  run: () => {},
                },
              }
            : {}),
        },
        n.ageMs !== undefined ? Date.now() - n.ageMs : Date.now(),
      );
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps -- seed once per mount
  }, []);
  return (
    <ToastProvider position={position} timeout={0} limit={MAX_NOTICES}>
      {null}
    </ToastProvider>
  );
}
