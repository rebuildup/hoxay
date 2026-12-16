import { describe, expect, test } from "bun:test";
import {
  scrollbarGrabOffset,
  scrollbarOffsetAt,
  scrollbarThumb,
  scrollbarVisible,
  type ScrollbarMetrics,
} from "./scrollbar.ts";

const m = (offset: number, max: number, rows: number): ScrollbarMetrics => ({
  offsetFromBottom: offset,
  maxOffsetFromBottom: max,
  viewportRows: rows,
});

describe("scrollbarVisible", () => {
  test("only scrollable panes show a bar", () => {
    expect(scrollbarVisible(m(0, 0, 24))).toBe(false);
    expect(scrollbarVisible(m(0, 10, 24))).toBe(true);
    expect(scrollbarVisible(m(5, 10, 24))).toBe(true);
  });
});

describe("scrollbarThumb", () => {
  test("thumb length is the viewport share of total rows", () => {
    const [top, len] = scrollbarThumb(m(0, 100, 24))!;
    expect(len).toBeCloseTo(24 / 124, 9);
    // offset 0 (bottom) -> thumb flush with track bottom.
    expect(top + len).toBeCloseTo(1, 9);
  });

  test("thumb top tracks scrolled-from-top", () => {
    const [, len] = scrollbarThumb(m(0, 100, 24))!;
    const travel = 1 - len;
    const [topBottom] = scrollbarThumb(m(0, 100, 24))!;
    const [topMid] = scrollbarThumb(m(50, 100, 24))!;
    const [topMax] = scrollbarThumb(m(100, 100, 24))!;
    expect(topBottom).toBeCloseTo(travel, 9);
    expect(topMid).toBeCloseTo(travel / 2, 9);
    expect(topMax).toBeCloseTo(0, 9);
  });

  test("degenerate metrics yield no thumb", () => {
    expect(scrollbarThumb(m(0, 0, 24))).toBeNull();
    expect(scrollbarThumb(m(0, 10, 0))).not.toBeNull();
  });
});

describe("scrollbarGrabOffset", () => {
  test("inside thumb returns pos - top, outside returns null", () => {
    const metrics = m(0, 100, 24);
    const [top, len] = scrollbarThumb(metrics)!;
    expect(scrollbarGrabOffset(metrics, top + len / 2)).toBeCloseTo(len / 2, 9);
    expect(scrollbarGrabOffset(metrics, top - 0.01)).toBeNull();
    expect(scrollbarGrabOffset(metrics, top + len + 0.01)).toBeNull();
  });
});

describe("scrollbarOffsetAt", () => {
  test("track click centers the thumb on the pointer", () => {
    const metrics = m(0, 100, 24);
    const offset = scrollbarOffsetAt(metrics, 0.25, null)!;
    const [top, len] = scrollbarThumb(m(offset, 100, 24))!;
    expect(top + len / 2).toBeCloseTo(0.25, 2);
  });

  test("drag preserves the grab offset", () => {
    const metrics = m(10, 100, 24);
    const grab = 0.05;
    const [top] = scrollbarThumb(metrics)!;
    expect(scrollbarOffsetAt(metrics, top + grab, grab)).toBe(10);
  });

  test("offset clamps to the reachable range", () => {
    const metrics = m(0, 100, 24);
    expect(scrollbarOffsetAt(metrics, -1, null)).toBe(100);
    expect(scrollbarOffsetAt(metrics, 2, null)).toBe(0);
    expect(scrollbarOffsetAt(m(0, 0, 24), 0.5, null)).toBeNull();
  });
});
