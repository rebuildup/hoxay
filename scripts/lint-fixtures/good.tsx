import type { CSSProperties } from "react";
import { Button } from "../../src/components/ui/actions/button.tsx";
import { Input } from "../../src/components/ui/fields/input.tsx";
import { SurfacePanelHeader } from "../../src/components/plugins/surfaceLayout.tsx";
import { StatusBadge } from "../../src/components/ui/feedback/status-badge.tsx";
import { Tooltip } from "../../src/components/ui/overlays/tooltip.tsx";

const paneStyle: CSSProperties = { position: "absolute", left: "10%", top: "20%" };

// Clean fixture: primitives used correctly, semantic exceptions carry a
// suppression with a reason, runtime styles are allowed.
export function GoodFixture() {
  return (
    <div>
      <Tooltip content="tip">
        <span>hover</span>
      </Tooltip>
      <Button title="Save" className="w-full">
        Save
      </Button>
      {/* oxlint-disable-next-line herdr-t3/no-raw-control -- semantic sidebar row, not a standalone control */}
      <button type="button" className="flex h-9 items-center px-2.5">
        row
      </button>
      <div style={paneStyle}>runtime-positioned pane</div>
      <Input />
      {/* AC-002 positive control: accessory slots take icon controls. */}
      <SurfacePanelHeader
        title="Section"
        actions={
          <Button size="icon-xs" variant="ghost" aria-label="Refresh section">
            <svg aria-hidden="true" />
          </Button>
        }
      />
      {/* AC-003 positive control: status goes through StatusBadge. */}
      <StatusBadge status="ok" size="sm">
        Connected
      </StatusBadge>
    </div>
  );
}
