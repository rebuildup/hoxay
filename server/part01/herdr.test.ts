import { describe, expect, test } from "bun:test";
import { makeLineReader, subscribeEvents, type SubscribeHandlers } from "./herdr.ts";
import type { ByteStream, SocketHandlers } from "../part02/socket.ts";

describe("makeLineReader", () => {
  test("splits JSON lines across chunk boundaries", () => {
    const lines: string[] = [];
    const read = makeLineReader(1024, (line) => lines.push(line), () => {});
    const encoder = new TextEncoder();
    const payload = encoder.encode('{"a":1}\n{"b":2}\n');
    read(payload.subarray(0, 5));
    read(payload.subarray(5, 9));
    read(payload.subarray(9));
    expect(lines).toEqual(['{"a":1}', '{"b":2}']);
  });

  test("reports overflow once and stops", () => {
    const lines: string[] = [];
    let overflows = 0;
    const read = makeLineReader(4, (line) => lines.push(line), () => overflows++);
    read(new TextEncoder().encode("12345\n"));
    read(new TextEncoder().encode("6\n"));
    expect(overflows).toBe(1);
    expect(lines).toEqual([]);
  });

  test("handles a line exactly at the limit", () => {
    const lines: string[] = [];
    const read = makeLineReader(5, (line) => lines.push(line), () => {});
    read(new TextEncoder().encode("12345\n"));
    expect(lines).toEqual(["12345"]);
  });
});

/*
 * events.subscribe start bound (issue #649): until `subscription_started`
 * arrives the subscription is not real. A hung connect or a silent socket
 * must fail into onError/onClose so the session's recovery path engages —
 * previously the subscription looked alive forever and every structure
 * event silently stopped.
 */
describe("subscribeEvents start bound", () => {
  class FakeStream implements ByteStream {
    ended = false;
    write(): void {}
    end(): void {
      this.ended = true;
    }
  }

  const sleep = (ms: number) => new Promise((r) => setTimeout(r, ms));

  function handlers(): SubscribeHandlers & { events: string[] } {
    const h = {
      events: [] as string[],
      onEvent: () => h.events.push("event"),
      onStarted: () => h.events.push("started"),
      onError: (err: Error) => h.events.push(`error:${err.message}`),
      onClose: () => h.events.push("close"),
    };
    return h;
  }

  test("a connect that never resolves fails into onError/onClose", async () => {
    const h = handlers();
    subscribeEvents(
      [{ type: "pane.updated" }],
      h,
      () => new Promise<ByteStream>(() => {}), // hangs forever
      "fake-sock",
      40,
    );
    await sleep(120);
    expect(h.events.some((e) => e.startsWith("error:"))).toBe(true);
    expect(h.events).toContain("close");
    expect(h.events).not.toContain("started");
  });

  test("a connected socket that never answers the subscribe fails the same way", async () => {
    const stream = new FakeStream();
    const h = handlers();
    subscribeEvents(
      [{ type: "pane.updated" }],
      h,
      () => Promise.resolve(stream),
      "fake-sock",
      40,
    );
    await sleep(120);
    expect(h.events.some((e) => e.startsWith("error:events.subscribe did not start"))).toBe(true);
    expect(h.events).toContain("close");
    expect(stream.ended).toBe(true);
  });

  test("subscription_started clears the bound and streams events", async () => {
    const written: (string | Uint8Array)[] = [];
    const stream: ByteStream = {
      write(data) {
        written.push(data);
      },
      end() {},
    };
    let sink: SocketHandlers | null = null;
    const h = handlers();
    subscribeEvents(
      [{ type: "pane.updated" }],
      h,
      (handlers) => {
        sink = handlers;
        return Promise.resolve(stream);
      },
      "fake-sock",
      60,
    );
    // The subscribe request goes out on connect; learn its id, then answer
    // like a healthy herdr.
    await sleep(10);
    const requestLine = written
      .map((d) => (typeof d === "string" ? d : new TextDecoder().decode(d)))
      .join("")
      .trim();
    const request = JSON.parse(requestLine) as { id: string };
    const encoder = new TextEncoder();
    sink!.data(
      encoder.encode(`${JSON.stringify({ id: request.id, result: { type: "subscription_started" } })}\n`),
    );
    await sleep(10);
    expect(h.events).toContain("started");
    // Past the bound: a started subscription must not be failed.
    await sleep(120);
    expect(h.events).not.toContain("close");
    // Events stream afterwards.
    sink!.data(
      encoder.encode(`${JSON.stringify({ event: "pane.updated", data: {} })}\n`),
    );
    await sleep(10);
    expect(h.events).toContain("event");
  });
});
