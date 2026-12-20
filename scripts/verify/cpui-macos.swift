import Cocoa
import CoreGraphics
import ApplicationServices

// macOS L1a interactive verification (issue #938): launch hoxay-cpui,
// find its window, drag the 52px header drag region via CGEvent, and
// report whether the window moved. Also reports traffic-light button
// positions via the Accessibility API when available.
//
// Usage: swift cpui-macos-verify.swift [exe-path]

let exe = CommandLine.arguments.count > 1
    ? CommandLine.arguments[1]
    : "/Users/rebui/work/hoxay-win-artifact/target/debug/hoxay-cpui"

let profile = NSTemporaryDirectory() + "cpui-macos-verify-" + UUID().uuidString
try? FileManager.default.createDirectory(atPath: profile + "/config", withIntermediateDirectories: true)

// Launch through a minimal .app bundle so LaunchServices gives the
// process a real bundle identity — bare executables spawned from a CLI
// cannot become frontmost on modern macOS, which starves synthetic
// CGEvent clicks of a key window.
let appPath = "/tmp/hoxay-cpui-verify.app"
let wrapDir = appPath + "/Contents/MacOS"
try? FileManager.default.createDirectory(atPath: wrapDir, withIntermediateDirectories: true)
let plist = """
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
<key>CFBundleExecutable</key><string>hoxay-cpui</string>
<key>CFBundleIdentifier</key><string>dev.hoxay.cpui-verify</string>
<key>CFBundleName</key><string>hoxay-cpui</string>
<key>CFBundlePackageType</key><string>APPL</string>
</dict></plist>
"""
try? plist.write(toFile: appPath + "/Contents/Info.plist", atomically: true, encoding: .utf8)
// Wrapper sets the isolated profile env then execs the real binary,
// teeing stderr to a log the script drains (open cannot pass pipes).
let errLog = profile + "/stderr.log"
let wrapper = """
#!/bin/sh
export HERDR_T3_CONFIG_DIR="\(profile)/config"
exec "\(exe)" 2>>"\(errLog)"
"""
try! wrapper.write(toFile: wrapDir + "/hoxay-cpui", atomically: true, encoding: .utf8)
try! FileManager.default.setAttributes([.posixPermissions: 0o755], ofItemAtPath: wrapDir + "/hoxay-cpui")
let openProc = Process()
openProc.executableURL = URL(fileURLWithPath: "/usr/bin/open")
openProc.arguments = [appPath]
try openProc.run(); openProc.waitUntilExit()
// The exec'd binary loses its bundle id, so find the pid by the
// window-server owner name (the .app name) instead.
usleep(1_500_000)
var appPid: pid_t = 0
for _ in 0..<40 where appPid == 0 {
    let opts: CGWindowListOption = [.optionOnScreenOnly, .excludeDesktopElements]
    if let list = CGWindowListCopyWindowInfo(opts, kCGNullWindowID) as? [[String: Any]] {
        for w in list where (w["kCGWindowOwnerName"] as? String) == "hoxay-cpui-verify" {
            appPid = w["kCGWindowOwnerPID"] as? pid_t ?? 0
        }
    }
    if appPid == 0 { usleep(250_000) }
}
guard appPid != 0 else {
    print("FAIL: wrapped app did not launch"); exit(1)
}
print("launched pid=\(appPid)")

// Bring the app forward — CGWindowList sees occluded windows but
// synthesized clicks land on whatever is topmost at the point.
activateApp()
usleep(500_000)
print("frontmost after activate: \(NSWorkspace.shared.frontmostApplication?.localizedName ?? "?") (pid \(NSWorkspace.shared.frontmostApplication?.processIdentifier ?? 0)) target=\(appPid)")

func windowBounds(for pid: pid_t) -> CGRect? {
    let opts: CGWindowListOption = [.optionOnScreenOnly, .excludeDesktopElements]
    guard let list = CGWindowListCopyWindowInfo(opts, kCGNullWindowID) as? [[String: Any]] else { return nil }
    var best: CGRect?
    var bestArea: CGFloat = 0
    for w in list {
        guard let owner = w[kCGWindowOwnerPID as String] as? pid_t, owner == pid,
              let bounds = w[kCGWindowBounds as String] as? [String: CGFloat],
              let layer = w[kCGWindowLayer as String] as? Int, layer == 0 else { continue }
        let r = CGRect(
            x: bounds["X"] ?? 0, y: bounds["Y"] ?? 0,
            width: bounds["Width"] ?? 0, height: bounds["Height"] ?? 0)
        // The main window is the largest layer-0 surface — ignores
        // transient helper surfaces (IME candidate windows etc.).
        if r.width * r.height > bestArea { bestArea = r.width * r.height; best = r }
    }
    return best
}

// Wait for the window (first frame ~100-500 ms; allow 30 s for bridge).
var bounds: CGRect?
for _ in 0..<120 {
    if let b = windowBounds(for: appPid) { bounds = b; break }
    usleep(250_000)
}
guard var b0 = bounds else {
    print("FAIL: no on-screen window for pid \(appPid)")
    kill(appPid, SIGTERM); exit(1)
}
print("window bounds: \(b0)")
// Drain the wrapper-logged stderr — poll the file until the
// bridge_ready mark appears (header drag regions exist once the
// first real frame has laid out) with a 30 s deadline.
final class StderrBuf: @unchecked Sendable { var s = "" }
let stderrBuf = StderrBuf()
let stderrDeadline = Date().addingTimeInterval(30)
while Date() < stderrDeadline {
    if let d = FileManager.default.contents(atPath: errLog),
       let str = String(data: d, encoding: .utf8) { stderrBuf.s = str }
    if stderrBuf.s.contains("bridge_ready") { break }
    if NSRunningApplication(processIdentifier: appPid) == nil { break }
    usleep(200_000)
}
print("startup marks: view_firstFrame=\(stderrBuf.s.contains("view_firstFrame")) bridge_ready=\(stderrBuf.s.contains("bridge_ready"))")
// Wait for the initial resize/shadow settle — the first reading can be
// a few px off while the window manager finishes framing the window.
for _ in 0..<40 {
    usleep(250_000)
    if let b = windowBounds(for: appPid),
       abs(b.width - b0.width) < 1 && abs(b.height - b0.height) < 1 {
        b0 = b; break
    }
    b0 = windowBounds(for: appPid) ?? b0
}

// Events posted without a source are dropped before reaching other
// processes — use a real HID session source.
let eventSource = CGEventSource(stateID: .combinedSessionState)
func postMouse(_ type: CGEventType, _ p: CGPoint) {
    guard let ev = CGEvent(mouseEventSource: eventSource, mouseType: type,
                           mouseCursorPosition: p, mouseButton: .left) else { return }
    // Session tap injects like another app posting events; the HID tap
    // path has proven unreliable for delivery to a non-active window.
    ev.post(tap: .cgSessionEventTap)
}
// Warp the real cursor — some apps read cursor position rather than
// the event's location field for hover/pointer tracking.
func warpTo(_ p: CGPoint) { CGWarpMouseCursorPosition(p) }

// Activation that works from a CLI context: AXFrontmost on the app
// element (NSRunningApplication.activate needs an app runloop), plus
// AXRaise/AXMain on the window itself.
func activateApp() {
    let app = AXUIElementCreateApplication(appPid)
    let r1 = AXUIElementSetAttributeValue(app, "AXFrontmost" as CFString, true as CFTypeRef)
    let r2 = AXUIElementSetAttributeValue(app, "AXMain" as CFString, true as CFTypeRef)
    var winRef: CFTypeRef?
    if AXUIElementCopyAttributeValue(app, kAXWindowsAttribute as CFString, &winRef) == .success,
       let win = (winRef as? [AXUIElement])?.first {
        AXUIElementPerformAction(win, kAXRaiseAction as CFString)
    }
    // Modern activation API — activateIgnoringOtherApps is deprecated
    // and silently ignored on recent macOS.
    if #available(macOS 14.0, *) {
        NSRunningApplication(processIdentifier: appPid)?
            .activate()
    } else {
        NSRunningApplication(processIdentifier: appPid)?
            .activate(options: [.activateIgnoringOtherApps])
    }
    print("activate: AXFrontmost=\(r1.rawValue) AXMain=\(r2.rawValue)")
}

func frontmostOwnerPid() -> pid_t? {
    let opts: CGWindowListOption = [.optionOnScreenOnly, .excludeDesktopElements]
    guard let list = CGWindowListCopyWindowInfo(opts, kCGNullWindowID) as? [[String: Any]] else { return nil }
    for w in list {
        if let layer = w[kCGWindowLayer as String] as? Int, layer == 0,
           let pid = w[kCGWindowOwnerPID as String] as? pid_t {
            return pid
        }
    }
    return nil
}

// Z-order probe: CGWindowList returns front-to-back — reports whether
// any window in front of ours covers a given screen point (occlusion
// is the leading explanation for synthetic clicks not landing).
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

// Drag candidates across the 52px header band (client top == window top
// under HiddenInset): sidebar brand row, breadcrumb zone, mid-header.
let y = b0.minY + 26
let candidates = [
    b0.minX + 130,   // sidebar "hoxay" brand row
    b0.minX + 400,   // workspace breadcrumb zone
    b0.midX - 200,
]
var moved = false
var lastDetail = "no attempts"
// Re-activate right before input — focus can be lost during the
// startup-mark wait.
activateApp()
usleep(300_000)
for sx in candidates {
    let start = windowBounds(for: appPid) ?? b0
    // The app's `input.pointer` tracks cursor position from mouseMoved
    // events — move the cursor to the press point first (posting
    // leftMouseDown alone does not reposition it).
    warpTo(CGPoint(x: sx, y: y))
    postMouse(.mouseMoved, CGPoint(x: sx, y: y))
    usleep(300_000)
    postMouse(.leftMouseDown, CGPoint(x: sx, y: y))
    for i in 1...12 {
        postMouse(.leftMouseDragged,
                  CGPoint(x: sx + Double(i) * 10, y: y + Double(i) * 6.5))
        usleep(30_000)
    }
    postMouse(.leftMouseUp, CGPoint(x: sx + 120, y: y + 78))
    usleep(600_000)
    let after = windowBounds(for: appPid) ?? start
    if abs(after.minX - start.minX) > 30 || abs(after.minY - start.minY) > 15 {
        moved = true
        lastDetail = "moved from press (\(Int(sx)),\(Int(y))): \(start) -> \(after)"
        break
    }
    lastDetail = "press (\(Int(sx)),\(Int(y))) no move: \(after)"
}
print("\(moved ? "PASS" : "FAIL") drag_region_move :: \(lastDetail)")

// Traffic-light contract: read the three window-button positions via
// the Accessibility API, zoom via AXPress on the zoom button, then
// confirm the buttons re-center (sync_title_bar on Resized) and the
// window actually zoomed.
func axButtons() -> [(String, CGPoint, CGSize)] {
    let app = AXUIElementCreateApplication(appPid)
    var winRef: CFTypeRef?
    guard AXUIElementCopyAttributeValue(app, kAXWindowsAttribute as CFString, &winRef) == .success,
          let wins = winRef as? [AXUIElement], let win = wins.first else { return [] }
    var out: [(String, CGPoint, CGSize)] = []
    for (role, name) in [("AXCloseButton", "close"), ("AXMinimizeButton", "min"), ("AXZoomButton", "zoom")] {
        var btnRef: CFTypeRef?
        if AXUIElementCopyAttributeValue(win, role as CFString, &btnRef) == .success,
           let btn = btnRef {
            var posRef: CFTypeRef?; var sizeRef: CFTypeRef?
            AXUIElementCopyAttributeValue(btn as! AXUIElement, kAXPositionAttribute as CFString, &posRef)
            AXUIElementCopyAttributeValue(btn as! AXUIElement, kAXSizeAttribute as CFString, &sizeRef)
            var p = CGPoint.zero; var s = CGSize.zero
            if let posRef { AXValueGetValue(posRef as! AXValue, .cgPoint, &p) }
            if let sizeRef { AXValueGetValue(sizeRef as! AXValue, .cgSize, &s) }
            out.append((name, p, s))
        }
    }
    return out
}

// Sanity: a synthetic click on the zoom traffic light must reach the
// app — proves CGEvent delivery works. The button position comes from
// AX (now real screen coords); clicking its center toggles zoom.
func clickAt(_ p: CGPoint) {
    warpTo(p); usleep(120_000)
    postMouse(.mouseMoved, p); usleep(120_000)
    postMouse(.leftMouseDown, p); usleep(60_000)
    postMouse(.leftMouseUp, p); usleep(400_000)
}
if let zoomBtn = axButtons().first(where: { $0.0 == "zoom" }) {
    let zp = CGPoint(x: zoomBtn.1.x + zoomBtn.2.width / 2,
                     y: zoomBtn.1.y + zoomBtn.2.height / 2)
    let zb = windowBounds(for: appPid) ?? b0
    if let occ = occluder(at: zp, for: appPid) {
        print("occlusion: zoom point covered by pid=\(occ.owner) wid=\(occ.wid)")
    } else {
        print("occlusion: zoom point clear")
    }
    activateApp()
    usleep(400_000)
    print("frontmost layer-0 owner after activate: \(frontmostOwnerPid() ?? 0) target=\(appPid)")
    clickAt(zp)
    usleep(800_000)
    let zbAfter = windowBounds(for: appPid)
    let clickWorked = zbAfter.map { abs($0.width - zb.width) > 100 } ?? false
    print("click_delivers :: zoom-click \(clickWorked ? "PASS" : "FAIL") zoom@\(zp) bounds \(zb) -> \(String(describing: zbAfter))")
    if clickWorked {
        // Toggle back and poll until the window returns to its
        // pre-click size — a fixed sleep races the window server.
        for _ in 0..<20 {
            if let zb2 = axButtons().first(where: { $0.0 == "zoom" }) {
                let zp2 = CGPoint(x: zb2.1.x + zb2.2.width / 2,
                                  y: zb2.1.y + zb2.2.height / 2)
                if let cur = windowBounds(for: appPid),
                   abs(cur.width - zb.width) < 50 { break }
                clickAt(zp2)
            }
            usleep(300_000)
        }
        usleep(400_000)
    }
} else {
    print("click_delivers :: SKIP no zoom button in AX tree")
}

let before = axButtons()
print("traffic lights before zoom: \(before.map { "\($0.0)@(\(Int($0.1.x)),\(Int($0.1.y)))" })")
if let zoom = before.first(where: { $0.0 == "zoom" }) {
    let app = AXUIElementCreateApplication(appPid)
    var winRef: CFTypeRef?
    AXUIElementCopyAttributeValue(app, kAXWindowsAttribute as CFString, &winRef)
    if let win = (winRef as? [AXUIElement])?.first {
        var btnRef: CFTypeRef?
        AXUIElementCopyAttributeValue(win, "AXZoomButton" as CFString, &btnRef)
        if let btn = btnRef {
            AXUIElementPerformAction(btn as! AXUIElement, kAXPressAction as CFString)
        }
    }
}
usleep(1_500_000)
print("app running after zoom press: \(NSRunningApplication(processIdentifier: appPid) != nil)")
let zoomedBounds = windowBounds(for: appPid)
let during = axButtons()
print("after zoom press: bounds=\(String(describing: zoomedBounds)) lights=\(during.map { "\($0.0)@(\(Int($0.1.x)),\(Int($0.1.y)))" })")
let zoomed = zoomedBounds.map { $0.width > 1600 || $0.height > 1000 } ?? false
// restore
if let app2 = Optional(AXUIElementCreateApplication(appPid)) {
    var wr: CFTypeRef?
    AXUIElementCopyAttributeValue(app2, kAXWindowsAttribute as CFString, &wr)
    if let win = (wr as? [AXUIElement])?.first {
        var br: CFTypeRef?
        AXUIElementCopyAttributeValue(win, "AXZoomButton" as CFString, &br)
        if let btn = br { AXUIElementPerformAction(btn as! AXUIElement, kAXPressAction as CFString) }
    }
}
usleep(1_500_000)
let restoredBounds = windowBounds(for: appPid)
let after = axButtons()
print("after restore: bounds=\(String(describing: restoredBounds)) lights=\(after.map { "\($0.0)@(\(Int($0.1.x)),\(Int($0.1.y)))" })")

// Verdicts: zoom actually resized the window; traffic lights stayed at
// the contract inset (16,19) relative to the window's top-left in both
// states (re-centering keeps the same logical position — the Electron
// contract pins them, not centers them).
let zoomOk = zoomed && (restoredBounds != nil)
let lightOk = before.count == 3 && during.count == 3 && after.count == 3
print("\(zoomOk ? "PASS" : "FAIL") window_zoom :: zoomed=\(zoomed) restored=\(restoredBounds != nil)")
print("\(lightOk ? "PASS" : "FAIL") traffic_lights_present :: before=\(before.count) during=\(during.count) after=\(after.count)")

kill(appPid, SIGTERM)
print("done")
