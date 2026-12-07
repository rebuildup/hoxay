import { describe, expect, test } from "bun:test";
import { join } from "node:path";
import type { ComparisonClient } from "../part01/client.ts";
import { createNativeClient, startNativeHost } from "./native.ts";

const MOCK = join(import.meta.dir, "..", "fixtures_native-host.ts");

async function withClient<T>(fn: (client: ComparisonClient) => Promise<T>): Promise<T> {
  const host = await startNativeHost({ binPath: process.execPath, args: [MOCK] });
  try {
    return await fn(createNativeClient(host));
  } finally {
    await host.close();
  }
}

describe("the native client (issue #640)", () => {
  test("selects a workspace by id and reports the visible text", async () => {
    await withClient(async (client) => {
      await client.selectWorkspace("wf-agents", "w2");
      const text = await client.visibleText();
      expect(text).toContain("hoxay");
      // The mock switches the selection to the workspace it was given.
      expect(text).toContain("wf-agents");
    });
  });

  test("fails loudly when the workspace is not shown", async () => {
    await withClient(async (client) => {
      await expect(client.selectWorkspace("nope", "w9")).rejects.toThrow(/does not show the workspace/);
    });
  });

  test("a missing affordance degrades the check instead of failing the run", async () => {
    await withClient(async (client) => {
      // The native shell has no collapsible agent shelves — the verb answers
      // "not available" and the run continues.
      await client.expandAgentShelves();
      const text = await client.visibleText();
      expect(text).toContain("alpha");
    });
  });

  test("delivers text and keys to the focused surface", async () => {
    await withClient(async (client) => {
      await client.focusPane("w1:p1", "wf-edit");
      await client.sendText("hello-from-client");
      await client.pressKey("Escape");
      await client.pressKey("Enter");
    });
  });
});
