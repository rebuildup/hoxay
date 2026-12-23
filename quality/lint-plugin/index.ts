import { definePlugin } from "../../vendor/lint-plugins/oxlint/index.js";

import noNativeTitleTooltip from "./rules/no_native_title_tooltip.ts";
import noRawBadge from "./rules/no/raw-badge.ts";
import noRawControl from "./rules/no/raw-control.ts";
import noRawResizeObserver from "./rules/no_raw_resize_observer.ts";
import noStaticInlineStyle from "./rules/no_static_inline_style.ts";
import noTextButtonInSurfaceSlot from "./rules/no_text_button_in_surface_slot.ts";
import requireSuppressionReason from "./rules/require_suppression_reason.ts";

export default definePlugin({
  meta: { name: "herdr-t3" },
  rules: {
    "no-native-title-tooltip": noNativeTitleTooltip,
    "no-raw-badge": noRawBadge,
    "no-raw-control": noRawControl,
    "no-raw-resize-observer": noRawResizeObserver,
    "no-static-inline-style": noStaticInlineStyle,
    "no-text-button-in-surface-slot": noTextButtonInSurfaceSlot,
    "require-suppression-reason": requireSuppressionReason,
  },
});
