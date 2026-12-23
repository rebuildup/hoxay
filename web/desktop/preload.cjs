// Preload bridge for hoxay (issue #21, ADR-0005).
// Exposes the ClientFrame/ServerFrame contract over contextBridge + IPC.
// The renderer never touches Node or the herdr socket directly.
const { contextBridge, ipcRenderer } = require("electron");

// Forward renderer JS failures to the main-process diagnostic log. Only
// event metadata is sent — never frame payloads or terminal data.
const report = (kind, event) => {
  try {
    const err = event?.error ?? event?.reason;
    ipcRenderer.send("herdr-t3:diag", {
      kind,
      message: err?.message ?? String(event?.message ?? event?.reason ?? ""),
      stack: typeof err?.stack === "string" ? err.stack.slice(0, 2000) : undefined,
    });
  } catch {
    /* diagnostics must never break the renderer */
  }
};
window.addEventListener("error", (event) => report("error", event));
window.addEventListener("unhandledrejection", (event) => report("unhandledrejection", event));

contextBridge.exposeInMainWorld("herdrT3", {
  /** Send a ClientFrame to the bridge session in the main process. */
  sendFrame(frame) {
    ipcRenderer.send("herdr-t3:frame", frame);
  },
  /** Subscribe to ServerFrames pushed by the main process. */
  onFrame(listener) {
    const handler = (_event, frame) => listener(frame);
    ipcRenderer.on("herdr-t3:frame", handler);
    return () => ipcRenderer.removeListener("herdr-t3:frame", handler);
  },
  /** Bridge health (herdr reachability, socket, versions). */
  health() {
    return ipcRenderer.invoke("herdr-t3:health");
  },
  /** Latest session snapshot held by the main-process bridge session. */
  snapshot() {
    return ipcRenderer.invoke("herdr-t3:snapshot");
  },
  /** Bridge performance counters (issue #425). */
  metrics() {
    return ipcRenderer.invoke("herdr-t3:metrics");
  },
  /**
   * Read a built asset (e.g. a .wasm file under dist/assets) as bytes.
   * The packaged app loads dist/ over file:// where fetch() is refused;
   * the main process serves the file instead. Path stays inside dist/.
   */
  readAsset(urlPath) {
    return ipcRenderer.invoke("herdr-t3:asset", urlPath);
  },
  /** Resolved Ghostty palette, or null when Ghostty sync is unavailable. */
  ghosttyTheme() {
    return ipcRenderer.invoke("herdr-t3:ghostty");
  },
  /** Subscribe to Ghostty palette pushes (null = fallback to T3 theme). */
  onGhosttyTheme(listener) {
    const handler = (_event, palette) => listener(palette);
    ipcRenderer.on("herdr-t3:ghostty", handler);
    return () => ipcRenderer.removeListener("herdr-t3:ghostty", handler);
  },
  /**
   * Read a Ghostty `background-image` path as a data URL (PNG/JPEG only,
   * size-capped in the main process). Resolves null when unavailable.
   */
  ghosttyImage(filePath) {
    return ipcRenderer.invoke("herdr-t3:ghostty-image", filePath);
  },
  /**
   * Raw `<config>/keybinds.json` contents, or null when absent (#1279).
   * Synchronous on purpose: overrides must be configured before the
   * first keydown, and the file is tiny.
   */
  keybinds() {
    return ipcRenderer.sendSync("herdr-t3:keybinds");
  },
  /** Launch-at-login state; { supported:false } outside macOS/Windows. */
  loginItem() {
    return ipcRenderer.invoke("herdr-t3:login-item");
  },
  /** Set launch-at-login; resolves to the resulting OS state. */
  setLoginItem(openAtLogin) {
    return ipcRenderer.invoke("herdr-t3:login-item-set", openAtLogin === true);
  },
  /** Synchronous OS-fullscreen read (used for the macOS traffic-light inset). */
  getWindowFullscreenState() {
    return ipcRenderer.sendSync("herdr-t3:window-fullscreen-state") === true;
  },
  /** Push channel for OS-fullscreen transitions. */
  onWindowFullscreenStateChange(listener) {
    const handler = (_event, fullscreen) => {
      if (typeof fullscreen === "boolean") listener(fullscreen);
    };
    ipcRenderer.on("herdr-t3:window-fullscreen-state", handler);
    return () =>
      ipcRenderer.removeListener("herdr-t3:window-fullscreen-state", handler);
  },
  /**
   * Memory-watchdog pushes ({level,totalMb,baselineMb}) so the renderer can
   * shed caches before the main process hits its reload threshold (#499).
   */
  onMemoryPressure(listener) {
    const handler = (_event, push) => {
      if (push && typeof push === "object" && typeof push.level === "string") listener(push);
    };
    ipcRenderer.on("herdr-t3:memory-pressure", handler);
    return () => ipcRenderer.removeListener("herdr-t3:memory-pressure", handler);
  },
  /**
   * Renderer->main diagnostic report (stall forensics, issue #649).
   * Metadata only — the main process truncates every field before it hits
   * the log. Used by src/lib/client/diagProbe.ts for rpc timeouts and
   * event-loop stalls.
   */
  diag(payload) {
    ipcRenderer.send("herdr-t3:diag", payload);
  },
});
