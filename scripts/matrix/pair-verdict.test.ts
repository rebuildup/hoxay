/*
 * Counterexample tests for the #1015 fail-closed pair verdict
 * (2026-12-09 review): missing root / wrong surface / wrong state /
 * timeout / mismatch / not-present must all be rejected, and a
 * normal static pair must still be accepted.
 * Run: bun test scripts/matrix/pair-verdict.test.ts
 */
import { describe, expect, test } from "bun:test";
import { classifyPair, type LegState, type PairInput } from "./pair-verdict.ts";

const MACHINES_READY = {
  surface: "machines",
  machine: "fixture-alpha",
  kind: "ready",
  reason: null,
  contract: "machines.v1",
  version: 1,
  observations: 120,
};

const cpuiContent: LegState = {
  surface: "machines",
  status: "content",
  reason: null,
  states: [MACHINES_READY],
};
const elecContent: LegState = {
  surface: "machines",
  status: "content",
  reason: null,
  settled: true,
};
const elecError: LegState = {
  surface: "machines",
  status: "error",
  reason: "unreachable",
  settled: true,
};
const cpuiError: LegState = {
  surface: "machines",
  status: "error",
  reason: "unreachable",
  states: [
    { surface: "machines", machine: "fixture-alpha", kind: "unavailable", reason: "unreachable" },
  ],
};

function gated(over: Partial<PairInput> = {}): PairInput {
  return {
    surfaceGated: true,
    expectedSurface: "machines",
    cpui: cpuiContent,
    electron: elecContent,
    ...over,
  };
}

describe("classifyPair — acceptance", () => {
  test("static scenario is accepted without surface states", () => {
    expect(
      classifyPair({
        surfaceGated: false,
        expectedSurface: null,
        cpui: { surface: null, status: "unobserved", reason: null },
        electron: { surface: null, status: "absent", reason: null },
      }),
    ).toBe("static");
  });

  test("same terminal content state on the expected surface is valid", () => {
    expect(classifyPair(gated())).toBe("valid-content");
  });

  test("same terminal error state with same reason is valid", () => {
    expect(classifyPair(gated({ cpui: cpuiError, electron: elecError }))).toBe(
      "valid-error",
    );
  });
});

describe("classifyPair — rejections (fail-closed)", () => {
  test("missing electron root (absent) is invalid-unobserved", () => {
    expect(
      classifyPair(gated({ electron: { surface: null, status: "absent", reason: null } })),
    ).toBe("invalid-unobserved");
  });

  test("missing electron state file is invalid-unobserved", () => {
    expect(
      classifyPair(
        gated({ electron: { surface: null, status: "unobserved", reason: null } }),
      ),
    ).toBe("invalid-unobserved");
  });

  test("cpui leg never observed is invalid-unobserved", () => {
    expect(
      classifyPair(
        gated({ cpui: { surface: null, status: "unobserved", reason: null, states: [] } }),
      ),
    ).toBe("invalid-unobserved");
  });

  test("cpui settle timeout is invalid-loading", () => {
    expect(
      classifyPair(gated({ cpui: { ...cpuiContent, status: "loading" } })),
    ).toBe("invalid-loading");
  });

  test("electron settle timeout (settled=false) is invalid-loading", () => {
    expect(
      classifyPair(gated({ electron: { ...elecContent, status: "loading", settled: false } })),
    ).toBe("invalid-loading");
  });

  test("electron still loading is invalid-loading", () => {
    expect(
      classifyPair(gated({ electron: { ...elecContent, status: "loading" } })),
    ).toBe("invalid-loading");
  });

  test("wrong active surface on electron leg is invalid-mismatch", () => {
    expect(
      classifyPair(gated({ electron: { ...elecContent, surface: "sessions" } })),
    ).toBe("invalid-mismatch");
  });

  test("expected surface never reached terminal state on cpui is invalid-unobserved", () => {
    expect(
      classifyPair(
        gated({
          cpui: {
            surface: "sessions",
            status: "content",
            reason: null,
            states: [
              { surface: "sessions", machine: "local", kind: "ready", reason: null },
            ],
          },
        }),
      ),
    ).toBe("invalid-unobserved");
  });

  test("cpui active surface differs from expected is invalid-mismatch", () => {
    expect(
      classifyPair(
        gated({
          cpui: {
            ...cpuiContent,
            surface: "sessions",
            states: [
              MACHINES_READY,
              { surface: "sessions", machine: "local", kind: "ready", reason: null },
            ],
          },
        }),
      ),
    ).toBe("invalid-mismatch");
  });

  test("content vs error status mismatch is invalid-mismatch", () => {
    expect(classifyPair(gated({ electron: elecError }))).toBe("invalid-mismatch");
  });

  test("error reason mismatch is invalid-mismatch", () => {
    expect(
      classifyPair(
        gated({
          cpui: { ...cpuiError, reason: "unreachable" },
          electron: { ...elecError, reason: "not_installed" },
        }),
      ),
    ).toBe("invalid-mismatch");
  });

  test("unknown status on either leg is invalid-unknown", () => {
    expect(
      classifyPair(gated({ electron: { ...elecContent, status: "unknown" } })),
    ).toBe("invalid-unknown");
  });
});
