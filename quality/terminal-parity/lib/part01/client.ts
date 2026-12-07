/**
 * Client-agnostic interaction surface for the herdr TUI ⇄ hoxay comparison
 * corpus (issue #640).
 *
 * The corpus must be able to drive any client that renders the same shell:
 * today the herdr TUI (a pty) and the Electron app (CDP), and next the
 * native gpui client (the `live-herdr` fixture in `../../../../crates/ui-test-host`
 * speaks the same JSON-lines protocol the gpui adapter already uses).
 *
 * The tasks speak this interface instead of reaching into a driver's
 * transport, so a new client is a new implementation *here* rather than a
 * new branch inside every task.
 *
 * The interface grows with the corpus: only the operations the migrated
 * tasks actually use are declared, so nothing here is speculative.
 */

import { CdpClient, clickSelector, visibleBox } from "./cdp.ts";
import { terminalSelector } from "../part02/hoxay.ts";
import { TuiDriver } from "../part02/tui.ts";

/** Which client rendered the shell under measurement. */
export type Side = "tui" | "gui" | "native";

/** Run a herdr CLI command against the isolated session. */
export type HerdrRunner = (args: string[]) => string;
/** Run a herdr CLI command and parse its JSON payload. */
export type HerdrJsonRunner = <T>(args: string[]) => T;

export interface ComparisonClient {
  /**
   * Select a workspace: `label` is what the user sees, `workspaceId` is
   * the server-side truth the client may use to prove the switch.
   */
  selectWorkspace(label: string, workspaceId: string): Promise<void>;
  /** The text the user can see right now. */
  visibleText(): Promise<string>;
  /**
   * Expand the collapsed agent shelves the way a user would: the Attention
   * shelf is open by default, every other section is behind one click.
   */
  expandAgentShelves(): Promise<void>;
  /**
   * Bring a pane into focus the way a user does. `workspaceLabel` is the
   * label of the workspace the pane lives in — a client that renders one
   * workspace at a time (the GUI, and later the native client) has to
   * open it first; the TUI can focus a pane directly.
   */
  focusPane(paneId: string, workspaceLabel?: string): Promise<void>;
  /** Deliver literal text to the focused surface. */
  sendText(text: string): Promise<void>;
  /**
   * Deliver a key to the focused surface. The key is either a named key
   * ("Enter", "Escape", "ArrowDown", …) or a single character ("i").
   */
  pressKey(key: string): Promise<void>;
  /**
   * Scroll the focused pane up into its scrollback (`rows` > 0).
   * Optional: a client with no scroll affordance leaves it undefined
   * and the task reports the gap instead of faking a scroll.
   */
  scrollUp?(paneId: string, rows?: number): Promise<void>;
}

/* ------------------------------------------------------------------ */
/* shared helpers                                                      */
/* ------------------------------------------------------------------ */

const sleep = (ms: number) => new Promise((r) => setTimeout(r, ms));

const CTRL_B = 0x02;

export type KeyName = "Enter" | "Escape" | "Tab" | "Backspace" | "ArrowUp" | "ArrowDown";

const KEY_CODES: Record<KeyName, { key: string; code: string; vk: number }> = {
  Enter: { key: "Enter", code: "Enter", vk: 13 },
  Escape: { key: "Escape", code: "Escape", vk: 27 },
  Tab: { key: "Tab", code: "Tab", vk: 9 },
  Backspace: { key: "Backspace", code: "Backspace", vk: 8 },
  ArrowUp: { key: "ArrowUp", code: "ArrowUp", vk: 38 },
  ArrowDown: { key: "ArrowDown", code: "ArrowDown", vk: 40 },
};

/** Dispatch a key press to the Electron app (keyDown + keyUp). */
export async function pressKey(cdp: CdpClient, key: KeyName): Promise<void> {
  const spec = KEY_CODES[key];
  for (const type of ["keyDown", "keyUp"] as const) {
    await cdp.send("Input.dispatchKeyEvent", {
      type,
      key: spec.key,
      code: spec.code,
      windowsVirtualKeyCode: spec.vk,
      nativeVirtualKeyCode: spec.vk,
    });
  }
}

/** Press a key on the Electron app (the CDP transport). */
export async function pressChar(cdp: CdpClient, char: string): Promise<void> {
  for (const type of ["keyDown", "keyUp"] as const) {
    await cdp.send("Input.dispatchKeyEvent", { type, key: char, text: char });
  }
}

/** Visible text of the whole GUI document. */
export async function guiText(cdp: CdpClient): Promise<string> {
  return cdp.evaluate<string>("document.body.innerText");
}

/**
 * Click an element whose visible text matches, in the GUI.
 *
 * The app does not put a test id on the workspace rows, so the element
 * is found by its text. The *leaf-most* element carrying the text is
 * clicked: the row's own handler then runs through the bubbling, and
 * clicking a container would not.
 */
export async function clickByText(cdp: CdpClient, text: string): Promise<boolean> {
  const clicked = await cdp.evaluate<boolean>(
    `(() => {
      const wanted = ${JSON.stringify(text)};
      const visible = (el) => {
        const rect = el.getBoundingClientRect();
        return rect.width > 0 && rect.height > 0;
      };
      const carries = (el) => {
        const label = (el.innerText || el.textContent || '').trim();
        return label.length > 0 && label.length <= 120 && label.includes(wanted);
      };
      const candidates = Array.from(document.querySelectorAll('*')).filter(
        (el) => visible(el) && carries(el),
      );
      if (candidates.length === 0) return false;
      const leaf = candidates.find(
        (el) => !candidates.some((other) => other !== el && el.contains(other)),
      );
      if (!leaf) return false;
      leaf.click();
      return true;
    })()`,
  );
  return clicked;
}

/**
 * Focus a pane in the TUI: click it, then walk the focus with the prefix
 * directions until the server agrees. The server's focused pane is the
 * proof — the TUI's own screen is not.
 */
export async function focusPaneTui(
  driver: TuiDriver,
  herdrJson: HerdrJsonRunner,
  paneId: string,
): Promise<void> {
  await driver.clickPane();
  await sleep(400);
  const directions: number[][] = [
    [0x68], // prefix+h (left)
    [0x6a], // prefix+j (down)
    [0x6b], // prefix+k (up)
    [0x6c], // prefix+l (right)
  ];
  for (const direction of directions) {
    for (let attempt = 0; attempt < 3; attempt++) {
      if (focusedPane(herdrJson) === paneId) return;
      const before = focusedPane(herdrJson);
      await driver.send(new Uint8Array([CTRL_B]));
      await sleep(350);
      await driver.send(new Uint8Array(direction));
      await sleep(500);
      if (focusedPane(herdrJson) !== before) break;
    }
    if (focusedPane(herdrJson) === paneId) return;
  }
  throw new Error(`the TUI could not focus pane ${paneId} (focused=${focusedPane(herdrJson)})`);
}

/**
 * Open a workspace in the GUI and wait for its pane to be mounted.
 *
 * The GUI renders the selected workspace only, so a pane of another
 * workspace is simply not in the DOM — clicking it is impossible, not
 * merely slow.
 */
export async function openWorkspaceGui(
  cdp: CdpClient,
  label: string,
  paneId: string,
): Promise<void> {
  const deadline = Date.now() + 20_000;
  for (;;) {
    if (await visibleBox(cdp, terminalSelector(paneId))) return;
    if (Date.now() > deadline) {
      throw new Error(`the pane ${paneId} of ${label} never appeared in the client`);
    }
    await clickByText(cdp, label);
    await sleep(600);
  }
}

/** Click a pane's terminal surface until it takes the click. */
export async function focusPaneGui(cdp: CdpClient, paneSelector: string): Promise<void> {
  const deadline = Date.now() + 8_000;
  for (;;) {
    try {
      await clickSelector(cdp, paneSelector);
      await sleep(120);
      return;
    } catch (e) {
      if (Date.now() > deadline) throw e;
      await sleep(300);
    }
  }
}

/* ------------------------------------------------------------------ */
/* the herdr TUI client                                                */
/* ------------------------------------------------------------------ */

/**
 * Open the TUI's "Go to" picker and search for `query`.
 *
 * The picker searches agents *and* terminals, so the same interaction
 * reaches a workspace and an agent — which is what a user does to
 * answer an agent. The result is proven by the server's focused pane:
 * the picker's own screen is not proof that a jump happened.
 */
export async function gotoTuiQuery(
  driver: TuiDriver,
  herdrJson: HerdrJsonRunner,
  query: string,
  arrived?: (focusedPaneId: string) => boolean,
): Promise<string> {
  const before = focusedPane(herdrJson);
  let opened = false;
  for (let attempt = 0; attempt < 8 && !opened; attempt++) {
    // A chord that the client swallows leaves the action key in the
    // pane. Clearing the pane's input line first keeps the leftover
    // from being typed into the editor the next task drives.
    if (attempt > 0) {
      await driver.send(new Uint8Array([0x1b]));
      await sleep(150);
    }
    await driver.send(new Uint8Array([CTRL_B]));
    await sleep(400);
    await driver.send(new Uint8Array([0x67])); // prefix+g
    await sleep(800);
    opened = /Go to|search agents/i.test(driver.screenText());
  }
  if (!opened) throw new Error("the TUI goto picker never opened");
  // '/' enters the picker's search field — bare typing does not filter.
  await driver.sendText(`/${query}`);
  await sleep(600);
  await driver.send(new Uint8Array([0x0d])); // Enter
  // The jump is confirmed by the server with a bounded wait: the focus
  // event travels through the attach stream, and a loaded host can take
  // seconds to deliver it.
  const deadline = Date.now() + 8000;
  for (;;) {
    const focused = focusedPane(herdrJson);
    if (focused && (arrived ? arrived(focused) : focused !== before)) return focused;
    if (Date.now() > deadline) {
      throw new Error(`the TUI did not jump to ${query} (focused=${focused})`);
    }
    await sleep(300);
  }
}

/**
 * The pane the server considers focused (empty while no client owns the
 * focus). `pane current` answers "pane_not_found" in that state, so the
 * pane list carries the same information.
 */
export function focusedPane(herdrJson: HerdrJsonRunner): string {
  try {
    const out = herdrJson<{
      result?: { panes?: { pane_id?: string; focused?: boolean }[] };
    }>(["pane", "list"]);
    const focused = (out.result?.panes ?? []).find((p) => p.focused === true);
    return focused?.pane_id ?? "";
  } catch {
    return "";
  }
}

/** True when the pane belongs to the workspace the user picked. */
export function paneInWorkspace(
  herdrJson: HerdrJsonRunner,
  paneId: string,
  workspaceId: string,
): boolean {
  try {
    const listed = herdrJson<{
      result?: { panes?: { pane_id?: string; workspace_id?: string }[] };
    }>(["pane", "list"]);
    return (listed.result?.panes ?? []).some(
      (p) => p.pane_id === paneId && p.workspace_id === workspaceId,
    );
  } catch {
    return false;
  }
}

export function createTuiClient(
  driver: TuiDriver,
  herdrJson: HerdrJsonRunner,
): ComparisonClient {
  return {
    async selectWorkspace(label: string, workspaceId: string): Promise<void> {
      // The TUI proves the switch by the server's focused pane — the
      // picker's own screen is not proof that a jump happened.
      const focused = await gotoTuiQuery(driver, herdrJson, label, (paneId) =>
        paneInWorkspace(herdrJson, paneId, workspaceId),
      );
      if (!focused) throw new Error(`the TUI did not switch to ${label}`);
    },
    async visibleText(): Promise<string> {
      return driver.screenText();
    },
    async expandAgentShelves(): Promise<void> {
      // The TUI lists its agents in one flat section — nothing to expand.
    },
    async focusPane(paneId: string): Promise<void> {
      // The TUI can focus any pane directly — it does not render one
      // workspace at a time.
      await focusPaneTui(driver, herdrJson, paneId);
    },
    async sendText(text: string): Promise<void> {
      await driver.sendText(text);
    },
    async pressKey(key: string): Promise<void> {
      await driver.send(new Uint8Array(tuiKeyBytes(key)));
    },
  };
}

const TUI_KEY_BYTES: Record<string, number[]> = {
  Enter: [0x0d],
  Escape: [0x1b],
  Tab: [0x09],
  Backspace: [0x7f],
  ArrowUp: [0x1b, 0x5b, 0x41],
  ArrowDown: [0x1b, 0x5b, 0x42],
};

/** The bytes a named key (or a single character) is sent as. */
function tuiKeyBytes(key: string): number[] {
  const named = TUI_KEY_BYTES[key];
  if (named) return named;
  return [...key].map((c) => c.charCodeAt(0));
}

/* ------------------------------------------------------------------ */
/* the Electron client                                                 */
/* ------------------------------------------------------------------ */

const AGENT_SHELVES = ["Attention", "Working", "Done", "Idle", "Snoozed", "Settled"];

export function createElectronClient(cdp: CdpClient): ComparisonClient {
  return {
    async selectWorkspace(label: string): Promise<void> {
      await clickByText(cdp, label);
      await sleep(600);
    },
    async visibleText(): Promise<string> {
      return guiText(cdp);
    },
    async expandAgentShelves(): Promise<void> {
      await cdp.evaluate<boolean>(
        `(() => {
          const labels = ${JSON.stringify(AGENT_SHELVES)};
          let clicked = 0;
          for (const b of Array.from(document.querySelectorAll('button[aria-expanded="false"]'))) {
            const first = ((b.innerText || b.textContent || '').trim().split('\\n')[0] || '').trim();
            if (labels.includes(first)) { b.click(); clicked++; }
          }
          return clicked >= 0;
        })()`,
      );
      await sleep(800);
    },
    async focusPane(paneId: string, workspaceLabel?: string): Promise<void> {
      // The GUI renders the selected workspace only, so a pane of another
      // workspace is not in the DOM at all: open the workspace first, then
      // click the pane's terminal.
      if (workspaceLabel) {
        await openWorkspaceGui(cdp, workspaceLabel, paneId);
      }
      await focusPaneGui(cdp, terminalSelector(paneId));
    },
    async sendText(text: string): Promise<void> {
      await cdp.send("Input.insertText", { text });
    },
    async pressKey(key: string): Promise<void> {
      if (key in KEY_CODES) {
        await pressKey(cdp, key as KeyName);
        return;
      }
      await pressChar(cdp, key);
    },
  };
}
