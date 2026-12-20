import { describe, expect, it } from "bun:test";

import { safeWebUrl } from "./url.ts";

describe("safeWebUrl", () => {
  it("passes http and https URLs", () => {
    expect(safeWebUrl("http://example.com")).toBe("http://example.com");
    expect(safeWebUrl("https://example.com/a?b=c")).toBe("https://example.com/a?b=c");
  });

  it("rejects every other scheme and non-URLs", () => {
    for (const url of [
      "javascript:alert(1)",
      "file:///etc/passwd",
      "ftp://example.com",
      "mailto:a@b.c",
      "HTTPS://example.com",
      " https://example.com",
      "",
    ]) {
      expect(safeWebUrl(url)).toBeNull();
    }
  });
});
