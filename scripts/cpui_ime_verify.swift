import Cocoa
import CoreGraphics
import ApplicationServices
import Carbon

// macOS real-OS IME verification (issues #938/#1016, L1c/L1d of the
// #908 CPUI migration): launch hoxay-cpui against an *isolated* herdr
// session whose pane runs `cat`, focus the terminal, select the
// Japanese RomajiTyping input source, drive composition with
// synthetic CGEvent keystrokes, and verify the whole chain:
//
//   OS IME -> NSTextInputClient -> winit Ime events -> cpui
//   input.preedit/input.text -> feed_input -> engine composition ->
//   marked-text overlay + commit -> pty -> `cat` echo -> `herdr pane
//   read` (server-side truth).
//
// Evidence collected:
//   ime.preedit-not-committed :: pane read during composition does NOT
//     contain the typed text (marked text never reaches the pty)
//   ime.marked-text-pixels    :: window-image diff while composing
//     (the ImeView overlay drew the marked text)
//   ime.commit-reaches-pty    :: after Return, `herdr pane read` shows
//     the committed こんにちは (proves insertText/Commit -> pty)
//
// Usage: swift cpui_ime_verify.swift [exe-path] [session] [pane-id]
//        [evidence-dir]

let args = CommandLine.arguments
// Default: the debug build of the checkout this script lives in.
let cwd = FileManager.default.currentDirectoryPath
let defaultExe = cwd + "/target/debug/hoxay-cpui"
var exe = args.count > 1 ? args[1] : defaultExe
if !exe.hasPrefix("/") { exe = cwd + "/" + exe }
let session = args.count > 2 ? args[2] : "hoximeime"
let paneId = args.count > 3 ? args[3] : "w1:p1"
let evidenceDir = args.count > 4
    ? args[4]
    : cwd + "/docs/design/evidence/938-ime"

let profile = NSTemporaryDirectory() + "cpui_ime_verify-" + UUID().uuidString
try? FileManager.default.createDirectory(
    atPath: profile + "/config", withIntermediateDirectories: true)
try? FileManager.default.createDirectory(
    atPath: profile + "/state", withIntermediateDirectories: true)

let socket = NSHomeDirectory()
    + "/.config/herdr/sessions/\(session)/herdr.sock"
guard FileManager.default.fileExists(atPath: socket) else {
    print("FAIL: no socket at \(socket) — start `herdr --session \(session) server`")
    exit(1)
}

// --- launch through a minimal .app bundle (same trick as
// cpui-macos-verify.swift: bare executables cannot become frontmost).
let appPath = "/tmp/hoxay-cpui_ime_verify.app"
let wrapDir = appPath + "/Contents/MacOS"
try? FileManager.default.createDirectory(atPath: wrapDir, withIntermediateDirectories: true)
let plist = """
<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0"><dict>
<key>CFBundleExecutable</key><string>hoxay-cpui</string>
<key>CFBundleIdentifier</key><string>dev.hoxay.cpui_ime_verify</string>
<key>CFBundleName</key><string>hoxay-cpui_ime_verify</string>
<key>CFBundlePackageType</key><string>APPL</string>
</dict></plist>
"""
try? plist.write(toFile: appPath + "/Contents/Info.plist", atomically: true, encoding: .utf8)
let errLog = profile + "/stderr.log"
let wrapper = """
#!/bin/sh
export HERDR_SOCKET="\(socket)"
export HERDR_T3_CONFIG_DIR="\(profile)/config"
export XDG_STATE_HOME="\(profile)/state"
export CPUI_TRACE=1
exec "\(exe)" 2>>"\(errLog)"
"""
try! wrapper.write(toFile: wrapDir + "/hoxay-cpui", atomically: true, encoding: .utf8)
try! FileManager.default.setAttributes([.posixPermissions: 0o755], ofItemAtPath: wrapDir + "/hoxay-cpui")
let openProc = Process()
openProc.executableURL = URL(fileURLWithPath: "/usr/bin/open")
openProc.arguments = [appPath]
try openProc.run(); openProc.waitUntilExit()
usleep(1_500_000)
var appPid: pid_t = 0
for _ in 0..<40 where appPid == 0 {
    let opts: CGWindowListOption = [.optionOnScreenOnly, .excludeDesktopElements]
    if let list = CGWindowListCopyWindowInfo(opts, kCGNullWindowID) as? [[String: Any]] {
        for w in list where (w["kCGWindowOwnerName"] as? String) == "hoxay-cpui_ime_verify" {
            appPid = w["kCGWindowOwnerPID"] as? pid_t ?? 0
        }
    }
    if appPid == 0 { usleep(250_000) }
}
guard appPid != 0 else {
    print("FAIL: wrapped app did not launch"); exit(1)
}
print("launched pid=\(appPid)")

func windowEntry(for pid: pid_t) -> [String: Any]? {
    let opts: CGWindowListOption = [.optionOnScreenOnly, .excludeDesktopElements]
    guard let list = CGWindowListCopyWindowInfo(opts, kCGNullWindowID) as? [[String: Any]] else { return nil }
    var best: [String: Any]?
    var bestArea: CGFloat = 0
    for w in list {
        guard let owner = w[kCGWindowOwnerPID as String] as? pid_t, owner == pid,
              let bounds = w[kCGWindowBounds as String] as? [String: CGFloat],
              let layer = w[kCGWindowLayer as String] as? Int, layer == 0 else { continue }
        let area = (bounds["Width"] ?? 0) * (bounds["Height"] ?? 0)
        if area > bestArea { bestArea = area; best = w }
    }
    return best
}

func windowBounds(for pid: pid_t) -> CGRect? {
    guard let w = windowEntry(for: pid),
          let b = w[kCGWindowBounds as String] as? [String: CGFloat] else { return nil }
    return CGRect(x: b["X"] ?? 0, y: b["Y"] ?? 0,
                  width: b["Width"] ?? 0, height: b["Height"] ?? 0)
}

var b0: CGRect?
for _ in 0..<120 {
    if let b = windowBounds(for: appPid) { b0 = b; break }
    usleep(250_000)
}
guard var bounds = b0 else {
    print("FAIL: no on-screen window for pid \(appPid)")
    kill(appPid, SIGTERM); exit(1)
}
print("window bounds: \(bounds)")

// Wait for first frame + bridge attach (isolated session is small,
// but allow 30 s).
var stderrBuf = ""
let deadline = Date().addingTimeInterval(30)
while Date() < deadline {
    if let d = FileManager.default.contents(atPath: errLog),
       let s = String(data: d, encoding: .utf8) { stderrBuf = s }
    if stderrBuf.contains("bridge_ready") { break }
    if NSRunningApplication(processIdentifier: appPid) == nil { break }
    usleep(200_000)
}
print("startup marks: firstFrame=\(stderrBuf.contains("view_firstFrame")) bridge_ready=\(stderrBuf.contains("bridge_ready"))")
usleep(1_000_000) // settle: attach stream + first terminal paint

// --- helpers -----------------------------------------------------------

let eventSource = CGEventSource(stateID: .combinedSessionState)
func postMouse(_ type: CGEventType, _ p: CGPoint) {
    guard let ev = CGEvent(mouseEventSource: eventSource, mouseType: type,
                           mouseCursorPosition: p, mouseButton: .left) else { return }
    ev.post(tap: .cgSessionEventTap)
}
func postKey(_ keycode: CGKeyCode, _ down: Bool) {
    guard let ev = CGEvent(keyboardEventSource: eventSource, virtualKey: keycode, keyDown: down) else { return }
    ev.post(tap: .cgSessionEventTap)
}
func typeKey(_ keycode: CGKeyCode) {
    postKey(keycode, true); usleep(50_000); postKey(keycode, false); usleep(90_000)
}
func warpTo(_ p: CGPoint) { CGWarpMouseCursorPosition(p) }

func activateApp() {
    let app = AXUIElementCreateApplication(appPid)
    AXUIElementSetAttributeValue(app, "AXFrontmost" as CFString, true as CFTypeRef)
    AXUIElementSetAttributeValue(app, "AXMain" as CFString, true as CFTypeRef)
    var winRef: CFTypeRef?
    if AXUIElementCopyAttributeValue(app, kAXWindowsAttribute as CFString, &winRef) == .success,
       let win = (winRef as? [AXUIElement])?.first {
        AXUIElementPerformAction(win, kAXRaiseAction as CFString)
    }
    if #available(macOS 14.0, *) {
        NSRunningApplication(processIdentifier: appPid)?.activate()
    } else {
        NSRunningApplication(processIdentifier: appPid)?
            .activate(options: [.activateIgnoringOtherApps])
    }
}

// --- window image capture + diff ---------------------------------------

// CGWindowListCreateImage is obsoleted on macOS 15+; `screencapture -l`
// still captures a single window by id. Returns a CGImage decoded from
// the PNG it writes.
var shotSeq = 0
func windowImage() -> CGImage? {
    guard let w = windowEntry(for: appPid),
          let wid = w[kCGWindowNumber as String] as? CGWindowID else { return nil }
    shotSeq += 1
    let path = profile + "/shot-\(shotSeq).png"
    let p = Process()
    p.executableURL = URL(fileURLWithPath: "/usr/sbin/screencapture")
    p.arguments = ["-x", "-o", "-l", String(wid), path]
    try? p.run()
    p.waitUntilExit()
    guard let src = CGImageSourceCreateWithURL(URL(fileURLWithPath: path) as CFURL, nil),
          let img = CGImageSourceCreateImageAtIndex(src, 0, nil) else { return nil }
    return img
}

func diffPixels(_ a: CGImage, _ b: CGImage) -> Int {
    guard a.width == b.width, a.height == b.height else { return -1 }
    let w = a.width, h = a.height
    let cs = CGColorSpaceCreateDeviceRGB()
    var count = 0
    let ba = CGContext(data: nil, width: w, height: h, bitsPerComponent: 8,
                       bytesPerRow: w * 4, space: cs,
                       bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue)!
    let bb = CGContext(data: nil, width: w, height: h, bitsPerComponent: 8,
                       bytesPerRow: w * 4, space: cs,
                       bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue)!
    ba.draw(a, in: CGRect(x: 0, y: 0, width: w, height: h))
    bb.draw(b, in: CGRect(x: 0, y: 0, width: w, height: h))
    let pa = ba.data!.assumingMemoryBound(to: UInt8.self)
    let pb = bb.data!.assumingMemoryBound(to: UInt8.self)
    // Skip the 64px header band (window chrome / traffic-light area can
    // animate independently of terminal content).
    for y in 64..<h {
        for x in 0..<w {
            let i = (y * w + x) * 4
            let d = abs(Int(pa[i]) - Int(pb[i]))
                + abs(Int(pa[i+1]) - Int(pb[i+1]))
                + abs(Int(pa[i+2]) - Int(pb[i+2]))
            if d > 60 { count += 1 }
        }
    }
    return count
}

func savePNG(_ img: CGImage, _ path: String) {
    let url = URL(fileURLWithPath: path)
    let dest = CGImageDestinationCreateWithURL(url as CFURL, "public.png" as CFString, 1, nil)!
    CGImageDestinationAddImage(dest, img, nil)
    CGImageDestinationFinalize(dest)
}

// --- pane read via herdr CLI -------------------------------------------

func paneRead() -> String {
    let p = Process()
    p.executableURL = URL(fileURLWithPath: "/usr/bin/env")
    p.arguments = ["herdr", "--session", session, "pane", "read", paneId, "--lines", "15"]
    let pipe = Pipe()
    p.standardOutput = pipe
    try? p.run()
    let data = pipe.fileHandleForReading.readDataToEndOfFile()
    p.waitUntilExit()
    return String(data: data, encoding: .utf8) ?? ""
}

// --- Japanese input source ---------------------------------------------

func inputSourceIDs() -> [String] {
    guard let list = TISCreateInputSourceList(nil, true)?.takeRetainedValue()
            as? [TISInputSource] else { return [] }
    return list.compactMap { src in
        guard let prop = TISGetInputSourceProperty(src, kTISPropertyInputSourceID) else { return nil }
        return Unmanaged<CFString>.fromOpaque(prop).takeUnretainedValue() as String
    }
}

func selectInputSource(containing needle: String) -> Bool {
    guard let list = TISCreateInputSourceList(nil, true)?.takeRetainedValue()
            as? [TISInputSource] else { return false }
    for src in list {
        guard let prop = TISGetInputSourceProperty(src, kTISPropertyInputSourceID),
              let id = Unmanaged<CFString>.fromOpaque(prop).takeUnretainedValue() as String?,
              id.contains(needle) else { continue }
        let err = TISSelectInputSource(src)
        print("input source select \(id): err=\(err)")
        return err == noErr
    }
    return false
}

func currentInputSourceID() -> String {
    guard let src = TISCopyCurrentKeyboardInputSource()?.takeRetainedValue(),
          let prop = TISGetInputSourceProperty(src, kTISPropertyInputSourceID) else { return "?" }
    return Unmanaged<CFString>.fromOpaque(prop).takeUnretainedValue() as String
}

// --- drive the verification --------------------------------------------

let baselineRead = paneRead()
print("baseline pane read tail: \(baselineRead.split(separator: "\n").last ?? "")")

// Focus the terminal pane: click inside the canvas (right of the
// sidebar, below the 52px header).
activateApp()
usleep(400_000)
let focusPoint = CGPoint(x: bounds.midX + bounds.width * 0.15,
                         y: bounds.midY)
warpTo(focusPoint)
postMouse(.mouseMoved, focusPoint); usleep(200_000)
postMouse(.leftMouseDown, focusPoint); usleep(60_000)
postMouse(.leftMouseUp, focusPoint)
usleep(600_000)
print("frontmost: \(NSWorkspace.shared.frontmostApplication?.localizedName ?? "?")")

// Isolate focus/click side effects from typing: read the pane right
// after the focus click, before any keystroke.
let postClickRead = paneRead()
try? FileManager.default.createDirectory(atPath: evidenceDir, withIntermediateDirectories: true)
try? baselineRead.write(toFile: evidenceDir + "/pane-baseline.txt", atomically: true, encoding: .utf8)
try? postClickRead.write(toFile: evidenceDir + "/pane-postclick.txt", atomically: true, encoding: .utf8)
print("post-click pane read == baseline: \(postClickRead == baselineRead)")

let ids = inputSourceIDs()
print("input sources: \(ids.filter { $0.contains("Kotoeri") || $0.contains("inputmethod") })")
let selected = selectInputSource(containing: "Kotoeri")
print("ime_source_select :: \(selected ? "PASS" : "FAIL")")
if !selected {
    kill(appPid, SIGTERM); exit(1)
}
usleep(400_000)
print("current input source: \(currentInputSourceID())")

let baselineImg = windowImage()
try? FileManager.default.createDirectory(atPath: evidenceDir, withIntermediateDirectories: true)

// Type "konnitiha" (こんにちは) in hiragana mode — macOS virtual
// keycodes.
let romaji: [(String, CGKeyCode)] = [
    ("k", 40), ("o", 31), ("n", 45), ("n", 45), ("i", 34),
    ("t", 17), ("i", 34), ("h", 4), ("a", 0),
]
for (_, kc) in romaji { typeKey(kc) }
usleep(800_000)

// Issue #1654: macOS per-app input sources are keyed by bundle id, and
// TISSelectInputSource only affects this script's process — the wrapped
// app keeps whatever source it last used (ABC on a fresh bundle id), so
// Kotoeri never engages and no `ime enabled`/`preedit` events appear.
// Detect that here instead of failing later at the commit check.
let errText = (try? String(contentsOfFile: errLog, encoding: .utf8)) ?? ""
if !errText.contains("ime enabled") {
    print("FAIL ime_never_engaged :: the wrapped app's input source is not")
    print("  Kotoeri (bundle id dev.hoxay.cpui_ime_verify has no per-app")
    print("  IME selection).")
    print("  Fix: select a Japanese input source while the app is focused")
    print("  once (it is remembered per bundle id), or reuse a bundle id")
    print("  that already has one (e.g. dev.hoxay.cpui-ime-verify).")
    kill(appPid, SIGTERM)
    exit(1)
}

let compRead = paneRead()
try? compRead.write(toFile: evidenceDir + "/pane-composition.txt", atomically: true, encoding: .utf8)
let compImg = windowImage()
if let compImg { savePNG(compImg, evidenceDir + "/composition.png") }
if let baselineImg, let compImg {
    let d = diffPixels(baselineImg, compImg)
    print("ime.marked-text-pixels :: changed_px=\(d) \(d > 500 ? "PASS" : "FAIL")")
}
// `cat` echoes only committed text: any pane-output delta between the
// baseline read and the mid-composition read means marked text leaked
// to the pty early. The focus click itself is excluded via the
// post-click read (focus/mouse side effects are not composition).
let committedEarly = compRead != postClickRead
print("ime.preedit-not-committed :: \(committedEarly ? "FAIL (pty output during composition)" : "PASS")")
if committedEarly {
    print("--- baseline tail ---\n\(baselineRead.suffix(200))")
    print("--- postclick tail ---\n\(postClickRead.suffix(200))")
    print("--- composition tail ---\n\(compRead.suffix(200))")
}

// Commit with Return.
postKey(36, true); usleep(50_000); postKey(36, false)
usleep(1_200_000)

let finalRead = paneRead()
try? finalRead.write(toFile: evidenceDir + "/pane-final.txt", atomically: true, encoding: .utf8)
let committed = finalRead.contains("こんにちは") && finalRead != compRead
print("ime.commit-reaches-pty :: \(committed ? "PASS" : "FAIL") tail=\(finalRead.split(separator: "\n").last ?? "")")

let ok = committed && !committedEarly
print("\(ok ? "PASS" : "FAIL") real_os_ime :: session=\(session) pane=\(paneId)")

// Persist the IME event trace (CPUI_TRACE `cpui: ime` marks) and the
// forensics diag.jsonl `note_ime` ring as evidence.
usleep(300_000)
if let d = FileManager.default.contents(atPath: errLog),
   let s = String(data: d, encoding: .utf8) {
    let ime = s.split(separator: "\n")
        .filter { $0.contains("cpui: ime") }
        .joined(separator: "\n")
    try? ime.write(toFile: evidenceDir + "/ime-events.log",
                   atomically: true, encoding: .utf8)
}
let diag = profile + "/config/logs/diag.jsonl"
if let d = FileManager.default.contents(atPath: diag),
   let s = String(data: d, encoding: .utf8) {
    let ime = s.split(separator: "\n")
        .filter { $0.contains("\"ime\"") || $0.contains("ime.") }
        .joined(separator: "\n")
    try? ime.write(toFile: evidenceDir + "/diag-ime.jsonl",
                   atomically: true, encoding: .utf8)
}

kill(appPid, SIGTERM)
print("done")
