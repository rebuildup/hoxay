import Cocoa
import CoreGraphics
import ApplicationServices

// #1102 Phase 4 — real OS-input driver for the CPUI right-panel
// lifecycle leg. Attaches to an already-running hoxay-cpui instance
// (launched by cpui-panel.sh with the isolated fixture env), then
// performs the panel open/refresh/switch/close acts through the same
// event path a user takes: CGEvent keyboard for the ⌘K palette and
// CGEvent mouse for the docked tab bar's "Hide panel" button.
//
// No product debug surface is used: every act is real OS input against
// the packaged window. Evidence lands in the app's own diagnostics —
// HOXAY_CPUI_SURFACE_STATE_FILE transitions and the bridge's
// `[plugin-op]` lifecycle lines on stderr (captured by the caller).
//
// Usage:
//   swift cpui-panel-macos.swift --pid <pid> --ops-file <path> \
//        [--shot-dir <dir>] [--report <path>]
//
// Ops file: one act per line, `#` comments allowed.
//   palette <query>      ⌘K, type <query>, Return — resolves the first
//                        filtered palette row (same as a user pick).
//   palette-key <query>  same, but ends with Escape instead of Return
//                        (palette open/close probe).
//   click-hide-panel     click the docked tab bar's "Hide panel" button
//                        (right edge of the 52px strip, window coords).
//   click-at <fx> <fy>   click at window-relative fractions (0..1) —
//                        escape hatch for surface-internal buttons such
//                        as "Refresh sessions" once calibrated.
//   shot <name>          save a PNG of the app window into --shot-dir.
//   sleep <ms>           plain delay.
//   mark <label>         timestamped marker line in the report.

struct OpResult {
    var op: String
    var ok: Bool
    var detail: String
    var ms: Int
}

var results: [OpResult] = []
var marks: [(String, Int)] = [] // (label, ms since driver start)
let driverStart = Date()

func elapsedMs() -> Int { Int(Date().timeIntervalSince(driverStart) * 1000) }

// ---------- args ----------
var pid: pid_t = 0
var opsPath = ""
var shotDir = ""
var reportPath = ""
var args = CommandLine.arguments.dropFirst()
while let a = args.popFirst() {
    switch a {
    case "--pid": pid = pid_t(args.popFirst() ?? "0") ?? 0
    case "--ops-file": opsPath = args.popFirst() ?? ""
    case "--shot-dir": shotDir = args.popFirst() ?? ""
    case "--report": reportPath = args.popFirst() ?? ""
    default: break
    }
}
guard pid != 0, !opsPath.isEmpty else {
    FileHandle.standardError.write("usage: --pid <pid> --ops-file <path> [--shot-dir d] [--report p]\n".data(using: .utf8)!)
    exit(2)
}

// ---------- window / activation (same probes as cpui-macos.swift) ----

func windowBounds(for pid: pid_t, onScreenOnly: Bool = true) -> (rect: CGRect, id: CGWindowID)? {
    // OnScreenOnly misses windows while the display sleeps or the
    // window lives on another Space — callers that only need existence
    // pass onScreenOnly: false; input acts keep the strict default so
    // a click never lands on an invisible surface.
    let opts: CGWindowListOption = onScreenOnly
        ? [.optionOnScreenOnly, .excludeDesktopElements]
        : [.optionAll, .excludeDesktopElements]
    guard let list = CGWindowListCopyWindowInfo(opts, kCGNullWindowID) as? [[String: Any]] else { return nil }
    var best: (CGRect, CGWindowID)?
    var bestArea: CGFloat = 0
    for w in list {
        guard let owner = w[kCGWindowOwnerPID as String] as? pid_t, owner == pid,
              let bounds = w[kCGWindowBounds as String] as? [String: CGFloat],
              let layer = w[kCGWindowLayer as String] as? Int, layer == 0,
              let wid = w[kCGWindowNumber as String] as? CGWindowID else { continue }
        let r = CGRect(
            x: bounds["X"] ?? 0, y: bounds["Y"] ?? 0,
            width: bounds["Width"] ?? 0, height: bounds["Height"] ?? 0)
        if r.width * r.height > bestArea { bestArea = r.width * r.height; best = (r, wid) }
    }
    return best
}

func occluder(at p: CGPoint, for pid: pid_t) -> (owner: pid_t, wid: CGWindowID)? {
    let opts: CGWindowListOption = [.optionOnScreenOnly, .excludeDesktopElements]
    guard let list = CGWindowListCopyWindowInfo(opts, kCGNullWindowID) as? [[String: Any]] else { return nil }
    var seenOurs = false
    for w in list {
        guard let owner = w[kCGWindowOwnerPID as String] as? pid_t,
              let wid = w[kCGWindowNumber as String] as? CGWindowID,
              let bounds = w[kCGWindowBounds as String] as? [String: CGFloat],
              let layer = w[kCGWindowLayer as String] as? Int, layer == 0 else { continue }
        let r = CGRect(x: bounds["X"] ?? 0, y: bounds["Y"] ?? 0,
                       width: bounds["Width"] ?? 0, height: bounds["Height"] ?? 0)
        if owner == pid { seenOurs = true; continue }
        if !seenOurs && r.contains(p) { return (owner, wid) }
    }
    return nil
}

func frontmostOwnerPid() -> pid_t? {
    let opts: CGWindowListOption = [.optionOnScreenOnly, .excludeDesktopElements]
    guard let list = CGWindowListCopyWindowInfo(opts, kCGNullWindowID) as? [[String: Any]] else { return nil }
    for w in list {
        if let layer = w[kCGWindowLayer as String] as? Int, layer == 0,
           let p = w[kCGWindowOwnerPID as String] as? pid_t {
            return p
        }
    }
    return nil
}

func activateApp() {
    let app = AXUIElementCreateApplication(pid)
    AXUIElementSetAttributeValue(app, "AXFrontmost" as CFString, true as CFTypeRef)
    AXUIElementSetAttributeValue(app, "AXMain" as CFString, true as CFTypeRef)
    var winRef: CFTypeRef?
    if AXUIElementCopyAttributeValue(app, kAXWindowsAttribute as CFString, &winRef) == .success,
       let win = (winRef as? [AXUIElement])?.first {
        AXUIElementPerformAction(win, kAXRaiseAction as CFString)
    }
    if #available(macOS 14.0, *) {
        NSRunningApplication(processIdentifier: pid)?.activate()
    } else {
        NSRunningApplication(processIdentifier: pid)?.activate(options: [.activateIgnoringOtherApps])
    }
}

// Activation is asynchronous and the host terminal can re-assert
// focus the moment a helper exits — poll until the target is actually
// frontmost (bounded), re-issuing activate. HID key events route to
// the frontmost app's key window, so posting before this settles
// silently drops the act.
func ensureFrontmost(timeoutMs: Int = 3000) -> Bool {
    let deadline = Date().addingTimeInterval(Double(timeoutMs) / 1000.0)
    while Date() < deadline {
        if NSWorkspace.shared.frontmostApplication?.processIdentifier == pid {
            return true
        }
        activateApp()
        usleep(150_000)
    }
    return NSWorkspace.shared.frontmostApplication?.processIdentifier == pid
}

// ---------- input ----------

let eventSource = CGEventSource(stateID: .combinedSessionState)

func postMouse(_ type: CGEventType, _ p: CGPoint) {
    guard let ev = CGEvent(mouseEventSource: eventSource, mouseType: type,
                           mouseCursorPosition: p, mouseButton: .left) else { return }
    ev.post(tap: .cgSessionEventTap)
}
func warpTo(_ p: CGPoint) { CGWarpMouseCursorPosition(p) }

func clickAt(_ p: CGPoint) {
    warpTo(p); usleep(120_000)
    postMouse(.mouseMoved, p); usleep(120_000)
    postMouse(.leftMouseDown, p); usleep(60_000)
    postMouse(.leftMouseUp, p); usleep(400_000)
}

func postKey(_ keyCode: CGKeyCode, _ down: Bool, flags: CGEventFlags = []) {
    guard let ev = CGEvent(keyboardEventSource: eventSource, virtualKey: keyCode, keyDown: down) else { return }
    ev.flags = flags
    ev.post(tap: .cgSessionEventTap)
    usleep(20_000)
}

func postChord(_ keyCode: CGKeyCode, _ flags: CGEventFlags) {
    postKey(keyCode, true, flags: flags)
    postKey(keyCode, false, flags: flags)
    usleep(60_000)
}

// Text entry: unicode string on a neutral keycode — cpui builds
// `input.text` from the event's characters, which is what the palette
// query consumes. Key::Char leakage into `input.keys` is inert (the
// palette ignores non-special keys).
func postText(_ s: String) {
    for ch in s {
        var utf16 = Array(String(ch).utf16)
        for down in [true, false] {
            guard let ev = CGEvent(keyboardEventSource: eventSource, virtualKey: 0, keyDown: down) else { return }
            ev.keyboardSetUnicodeString(stringLength: utf16.count, unicodeString: &utf16)
            ev.post(tap: .cgSessionEventTap)
            usleep(25_000)
        }
    }
}

// Click the title-bar strip — makes the window key so HID keys route
// to it. ~22pt below the top edge is the draggable title bar on the
// standard chrome; harmless if it lands on a toolbar button row's
// padding.
func focusWindowKey() {
    guard let wb = windowBounds(for: pid) ?? windowBounds(for: pid, onScreenOnly: false) else { return }
    clickAt(CGPoint(x: wb.rect.midX, y: wb.rect.minY + 22))
    usleep(250_000)
}

// ANSI keycodes: Return=36, Escape=53, Backspace=51, 'k'=40.
// Settle delays are generous: under load the first frame after ⌘K can
// lag seconds, and text posted before the palette opens lands in the
// focused terminal instead — silently selecting row 0 on Return.
func paletteOpenAndType(_ query: String, commit: Bool) {
    postChord(40, .maskCommand) // ⌘K
    usleep(800_000)
    postText(query)
    usleep(600_000)
    if commit {
        postKey(36, true); postKey(36, false) // Return
    } else {
        postKey(53, true); postKey(53, false) // Escape
    }
    usleep(600_000)
}

// ---------- ops ----------

guard let opsText = try? String(contentsOfFile: opsPath, encoding: .utf8) else {
    FileHandle.standardError.write("cannot read ops file: \(opsPath)\n".data(using: .utf8)!)
    exit(2)
}

var bounds: CGRect? = nil
var boundsOffscreen = false
for i in 0..<120 {
    if let wb = windowBounds(for: pid) { bounds = wb.rect; break }
    // After ~10 s with nothing on-screen, accept an off-Space window —
    // display sleep makes OnScreenOnly empty; the ops still run and
    // their frontmost/occlusion probes report the truth.
    if i == 40, let wb = windowBounds(for: pid, onScreenOnly: false) {
        bounds = wb.rect; boundsOffscreen = true; break
    }
    usleep(250_000)
}
guard bounds != nil else {
    FileHandle.standardError.write("FAIL: no window for pid \(pid)\n".data(using: .utf8)!)
    exit(1)
}
if boundsOffscreen {
    print("note: window found off-screen/other-Space — input delivery is best-effort")
}
activateApp()
usleep(400_000)

for rawLine in opsText.split(separator: "\n", omittingEmptySubsequences: false) {
    let line = rawLine.trimmingCharacters(in: .whitespaces)
    if line.isEmpty || line.hasPrefix("#") { continue }
    let parts = line.split(separator: " ", omittingEmptySubsequences: true).map(String.init)
    guard let op = parts.first else { continue }
    let t0 = Date()
    var ok = true
    var detail = ""
    switch op {
    case "palette":
        let query = parts.dropFirst().joined(separator: " ")
        let front = ensureFrontmost()
        paletteOpenAndType(query, commit: true)
        detail = "⌘K + \"\(query)\" + Return\(front ? "" : " (frontmost NOT confirmed)")"
        ok = front
    case "palette-key":
        let query = parts.dropFirst().joined(separator: " ")
        let front = ensureFrontmost()
        paletteOpenAndType(query, commit: false)
        detail = "⌘K + \"\(query)\" + Escape\(front ? "" : " (frontmost NOT confirmed)")"
        ok = front
    case "click-hide-panel":
        guard let wb = windowBounds(for: pid) else {
            ok = false; detail = "no window"; break
        }
        let b = wb.rect
        // Docked tab bar: 52px strip at the window's top edge; "Hide
        // panel" is the last 24px control before the row's 6px right
        // padding → center ≈ (maxX-18, minY+26).
        let p = CGPoint(x: b.maxX - 18, y: b.minY + 26)
        if let occ = occluder(at: p, for: pid) {
            detail = "occluded by pid=\(occ.owner) wid=\(occ.wid)"
        } else {
            let front = ensureFrontmost()
            detail = "click (\(Int(p.x)),\(Int(p.y))) of \(b)\(front ? "" : " (frontmost NOT confirmed)")"
            ok = front
            clickAt(p)
        }
    case "click-at":
        guard parts.count >= 3, let fx = Double(parts[1]), let fy = Double(parts[2]),
              let wb = windowBounds(for: pid) else {
            ok = false; detail = "usage: click-at <fx> <fy>"; break
        }
        let b = wb.rect
        let p = CGPoint(x: b.minX + b.width * fx, y: b.minY + b.height * fy)
        if let occ = occluder(at: p, for: pid) {
            detail = "occluded by pid=\(occ.owner) wid=\(occ.wid)"
        } else {
            let front = ensureFrontmost()
            detail = "click (\(Int(p.x)),\(Int(p.y))) = (\(fx),\(fy)) of \(b)\(front ? "" : " (frontmost NOT confirmed)")"
            ok = front
            clickAt(p)
        }
    case "focus-window":
        let front = ensureFrontmost()
        if front { focusWindowKey() }
        detail = "title-bar click\(front ? "" : " (frontmost NOT confirmed)")"
        ok = front
    case "shot":
        let name = parts.count > 1 ? parts[1] : "shot"
        // Fall back to optionAll: a window on another Space or under
        // display sleep still captures via -l<wid>.
        guard !shotDir.isEmpty,
              let wb = windowBounds(for: pid) ?? windowBounds(for: pid, onScreenOnly: false) else {
            ok = false; detail = "no window"; break
        }
        // CGWindowListCreateImage is obsoleted on macOS 15+; the
        // window-id form of screencapture is the supported path.
        let path = shotDir + "/" + name + ".png"
        let proc = Process()
        proc.executableURL = URL(fileURLWithPath: "/usr/sbin/screencapture")
        proc.arguments = ["-x", "-o", "-l\(wb.id)", path]
        do {
            try proc.run()
            proc.waitUntilExit()
            ok = proc.terminationStatus == 0
            detail = ok ? path : "screencapture exit \(proc.terminationStatus)"
        } catch {
            ok = false; detail = "screencapture failed: \(error)"
        }
    case "sleep":
        let ms = parts.count > 1 ? Int(parts[1]) ?? 0 : 0
        usleep(UInt32(ms) * 1000)
        detail = "slept \(ms)ms"
    case "mark":
        let label = parts.dropFirst().joined(separator: " ")
        marks.append((label, elapsedMs()))
        detail = label
    default:
        ok = false; detail = "unknown op \(op)"
    }
    let ms = Int(Date().timeIntervalSince(t0) * 1000)
    results.append(OpResult(op: line, ok: ok, detail: detail, ms: ms))
    print("op[\(elapsedMs())ms] \(ok ? "ok" : "FAIL") \(line) :: \(detail)")
}

// ---------- report ----------
var report: [String: Any] = [
    "pid": Int(pid),
    "driver_ms": elapsedMs(),
    "window": (windowBounds(for: pid) ?? windowBounds(for: pid, onScreenOnly: false)).map { "\($0.rect)" } ?? NSNull(),
    "frontmost_pid": frontmostOwnerPid() ?? 0,
    "marks": marks.map { ["label": $0.0, "at_ms": $0.1] },
    "ops": results.map { ["op": $0.op, "ok": $0.ok, "detail": $0.detail, "ms": $0.ms] },
]
let json = try JSONSerialization.data(withJSONObject: report, options: [.prettyPrinted, .sortedKeys])
if !reportPath.isEmpty {
    try json.write(to: URL(fileURLWithPath: reportPath))
}
print(String(data: json, encoding: .utf8) ?? "{}")
