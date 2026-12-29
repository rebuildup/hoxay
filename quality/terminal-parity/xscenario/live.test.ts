import { expect, test } from "bun:test";
import { existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { join, resolve } from "node:path";

// Exercise the real lease, reaper and result writer, never a real herdr or cargo.
test("live fixture ownership and verdicts", () => {
  const root = resolve(import.meta.dir, "../../..");
  const runs = join(root, ".tmp/runs");
  mkdirSync(runs, { recursive: true });
  const dir = mkdtempSync(join(runs, "contract-"));
  const config = join(dir, "config");
  const existing = join(config, "herdr/sessions/busy");
  const marker = join(existing, ".hoxay-live-fixture");
  const bin = join(dir, "bin");
  const server = join(dir, "server");
  mkdirSync(existing, { recursive: true });
  mkdirSync(bin);
  mkdirSync(server);
  writeFileSync(join(server, "herdr"), `#!/usr/bin/env python3
import os, pathlib, socket, sys, time
assert sys.argv[1:] == ["--session", "fixture", "server"]
assert not os.getenv("HERDR_SOCKET")
home = pathlib.Path(os.environ["XDG_CONFIG_HOME"])
assert home != pathlib.Path(os.environ["AMBIENT_CONFIG"])
session = home / "herdr/sessions/fixture"
session.mkdir(parents=True)
sock = socket.socket(socket.AF_UNIX)
sock.bind(str(session / "herdr.sock"))
sock.listen()
time.sleep(30)
`, { mode: 0o755 });
  writeFileSync(join(bin, "cargo"), `#!/bin/sh
test -f "$XDG_CONFIG_HOME/herdr/sessions/fixture/.hoxay-live-fixture" || exit 10
case "$OUTCOME" in
  gap) echo 'no verified operation/readback: panel'; exit 1 ;;
  empty) echo 'test result: ok. 0 passed; 0 failed' ;;
  *) echo 'test result: ok. 1 passed; 0 failed' ;;
esac
`, { mode: 0o755 });
  writeFileSync(join(bin, "bun"), `#!/bin/sh
if [ "$OUTCOME" = teardown ] && [ "$1" = quality/harness/ui/reap-cli.ts ]; then
  "$REAL_BUN" "$@"
  exit 1
fi
exec "$REAL_BUN" "$@"
`, { mode: 0o755 });
  function run(session: string, outcome: string) {
    const out = join(dir, outcome);
    const result = Bun.spawnSync(["bash", "quality/terminal-parity/xscenario/live.sh",
      "panel", "--session", session, "--out", out], {
      cwd: root,
      env: {
        ...process.env, REAL_BUN: process.execPath, OUTCOME: outcome,
        PATH: `${server}:${bin}:${process.env.PATH}`, UI_VERIFY_STATE_DIR: dir,
        XDG_CONFIG_HOME: config, AMBIENT_CONFIG: config, HERDR_SOCKET: join(dir, "ambient"),
      },
      timeout: 15000,
    });
    return { code: result.exitCode, err: result.stderr.toString(), path: join(out, "results.json") };
  }
  try {
    writeFileSync(join(existing, "herdr.sock"), "foreign");
    expect(run("busy", "unmarked").err).toContain("refusing existing session");
    expect(existsSync(marker)).toBe(false);
    writeFileSync(marker, "foreign");
    expect(run("busy", "marked").err).toContain("refusing existing session");
    expect(readFileSync(marker, "utf8")).toBe("foreign");
    expect(readFileSync(join(existing, "herdr.sock"), "utf8")).toBe("foreign");
    for (const name of ["default", "../busy"]) expect(run(name, "invalid").code).toBe(64);
    for (const [outcome, code, status] of [
      ["ok", 0, "pass"], ["gap", 1, "fail"], ["empty", 2, "not_run"], ["teardown", 1, "pass"],
    ] as const) {
      const result = run("fixture", outcome);
      expect(result.code, result.err).toBe(code);
      const report = JSON.parse(readFileSync(result.path, "utf8"));
      expect(result.err).toContain(`results: ${report.diag_dir}/results.json`);
      expect(report.exit_code).toBe(code);
      expect(report.teardown).toBe(outcome === "teardown" ? "fail" : "pass");
      expect(report.legs[0].status).toBe(status);
      if (outcome === "gap") expect(report.legs[0].first_failure).toContain("no verified operation");
    }
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
}, 70000);
