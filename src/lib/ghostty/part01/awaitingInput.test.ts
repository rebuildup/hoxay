import { describe, expect, it } from "bun:test";
import { join } from "node:path";

import { createGhosttySessionWith } from "../part03/session.ts";
import { awaitingInput, detectAwaitingInput } from "./awaitingInput.ts";

const wasmPath = join(import.meta.dir, "../../../../shared/ghostty/libghostty-vt.wasm");
const compiled = await WebAssembly.compile(await Bun.file(wasmPath).arrayBuffer());

describe("detectAwaitingInput", () => {
  it("matches the Neovim E1568 hit-enter prompt", () => {
    expect(
      detectAwaitingInput(
        [
          "E1568: Terminal did not respond to DSR request for 'background' color.",
          "Startup may be slower. :help 'ttyfast'",
          "Press ENTER or type command to continue",
        ].join("\n"),
      ),
    ).toBe("Press ENTER or type command to continue");
  });

  it("matches pager and generic key-wait prompts", () => {
    expect(detectAwaitingInput("--More--")).toBe("--More--");
    expect(detectAwaitingInput("--More--(50%)")).toBe("--More--(50%)");
    expect(detectAwaitingInput("Press any key to continue")).toBe("Press any key to continue");
    expect(detectAwaitingInput("Hit ENTER or type command to continue")).toBe(
      "Hit ENTER or type command to continue",
    );
    expect(detectAwaitingInput("Press q to quit")).toBe("Press q to quit");
    expect(detectAwaitingInput("Press SPACE or ENTER to continue")).toBe(
      "Press SPACE or ENTER to continue",
    );
  });

  it("does not match ordinary screen text", () => {
    expect(detectAwaitingInput("user@host ~ %")).toBeNull();
    expect(detectAwaitingInput("")).toBeNull();
    expect(detectAwaitingInput("   \n\t")).toBeNull();
    // prose mentioning the words mid-line must not fire — prompts are
    // line-anchored
    expect(detectAwaitingInput("the docs say press enter to continue later")).toBeNull();
    expect(detectAwaitingInput("remember to press any key when done")).toBeNull();
    expect(detectAwaitingInput("output line\nPress")).toBeNull();
  });

  it("matches when the prompt is one line among several", () => {
    expect(
      detectAwaitingInput(
        ["~", "~", "file.txt  1,1  All", "Press ENTER or type command to continue"].join("\n"),
      ),
    ).toBe("Press ENTER or type command to continue");
  });
});

describe("awaitingInput against a live engine", () => {
  // The attach stream is a server-side screen blit: absolute-positioned
  // rows, no alternate-screen mode state (verified against herdr 0.9.5,
  // issue #651). This is the shape a waiting full-screen app produces.
  const blitRow = (y: number, text: string) => `\x1b[${y};1H${text.padEnd(80)}`;

  it("finds the prompt on the bottom rows of an attach blit", async () => {
    const s = await createGhosttySessionWith(compiled, { cols: 80, rows: 24 });
    try {
      s.write(
        "\x1b[?2026h\x1b[?25l\x1b[2J" +
          blitRow(1, "FAKE-TUI running") +
          blitRow(23, "E1568: Terminal did not respond to DSR request for 'background' color.") +
          blitRow(24, "Press ENTER or type command to continue") +
          "\x1b[24;40H\x1b[?25h",
      );
      expect(awaitingInput(s, 80)).toBe("Press ENTER or type command to continue");
      // the next blit (the app redrew after the keypress) clears the badge
      s.write("\x1b[?2026h\x1b[?25l" + blitRow(24, "nvim651.txt  1,1  All") + "\x1b[?25h\x1b[?2026l");
      expect(awaitingInput(s, 80)).toBeNull();
    } finally {
      s.dispose();
    }
  });

  it("stays quiet on an ordinary shell screen", async () => {
    const s = await createGhosttySessionWith(compiled, { cols: 80, rows: 24 });
    try {
      s.write("\x1b[2J\x1b[Hrebui@mac ~ % ls\r\nfile1  file2\r\nrebui@mac ~ % ");
      expect(awaitingInput(s, 80)).toBeNull();
    } finally {
      s.dispose();
    }
  });
});
