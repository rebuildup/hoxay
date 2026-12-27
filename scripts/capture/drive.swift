import Cocoa
import CoreGraphics
import Foundation

// Window-relative input driver for capture scenarios (#1474 C3/C4):
// posts real CGEvents (mouse move/click/right-click, keystrokes with
// modifier combos) at coordinates relative to the target app's largest
// layer-0 window, so scenario steps stay valid across window positions.
//
// Usage: swift drive.swift <pid> <drive-file>
// Drive file: one command per line, `#` comments and blank lines ok.
//   wait <ms>
//   move <x> <y>           window-relative point
//   click <x> <y>          left click at point
//   rclick <x> <y>        right click at point
//   dblclick <x> <y>
//   drag <x1> <y1> <x2> <y2> [ms]   left-button drag between points
//                                   (default 300ms, ~60fps dragged moves)
//   draghold <x1> <y1> <x2> <y2> <holdMs> [dragMs]
//                                   drag to (x2,y2), keep the button
//                                   held and post stationary dragged
//                                   events for holdMs (edge auto-scroll
//                                   window), then release
//   scroll <x> <y> <dyPx> [dxPx]    scroll-wheel stream at point —
//                                   ~10px pixel-delta events like a
//                                   trackpad gesture (dy positive =
//                                   scroll up / content down)
//   key <name>             keyDown+keyUp (name: return escape tab space
//                          delete left right up down home end f1-f12,
//                          or a single character)
//   keys <combo>           e.g. keys cmd+k, cmd+shift+p, ctrl+tab
// Coordinates are logical points in the window's own space (top-left
// origin), matching capture.png pixel space / dpr.

let args = CommandLine.arguments
guard args.count >= 3, let pid = Int32(args[1]) else {
    FileHandle.standardError.write("usage: drive.swift <pid> <drive-file>\n".data(using: .utf8)!)
    exit(2)
}
let drivePath = args[2]
guard let text = try? String(contentsOfFile: drivePath, encoding: .utf8) else {
    FileHandle.standardError.write("drive.swift: cannot read \(drivePath)\n".data(using: .utf8)!)
    exit(2)
}

// Locate the app's largest layer-0 window (same rule as cpui.sh).
func windowBounds() -> CGRect? {
    let list = CGWindowListCopyWindowInfo(.excludeDesktopElements, kCGNullWindowID) as! [[String: Any]]
    var best = (id: 0, area: 0, bounds: CGRect.zero)
    for w in list {
        guard (w["kCGWindowOwnerPID"] as? Int32) == pid,
              (w["kCGWindowLayer"] as? Int) == 0,
              let id = w["kCGWindowNumber"] as? Int,
              let b = w["kCGWindowBounds"] as? [String: Any],
              let bw = b["Width"] as? Double, let bh = b["Height"] as? Double,
              let bx = b["X"] as? Double, let by = b["Y"] as? Double
        else { continue }
        let area = Int(bw * bh)
        if area > best.area { best = (id, area, CGRect(x: bx, y: by, width: bw, height: bh)) }
    }
    return best.id != 0 ? best.bounds : nil
}

guard windowBounds() != nil else {
    FileHandle.standardError.write("drive.swift: no window for pid \(pid)\n".data(using: .utf8)!)
    exit(2)
}

// Key equivalents (menu shortcuts like ctrl+cmd+F) only fire while the
// target app is active — cpui.sh's AX raise can be revoked during the
// ready-wait, so re-assert activation before posting any events.
if let app = NSRunningApplication(processIdentifier: pid) {
    app.activate(options: [.activateAllWindows, .activateIgnoringOtherApps])
    RunLoop.current.run(until: Date().addingTimeInterval(0.5))
}

let source = CGEventSource(stateID: .combinedSessionState)
func post(_ ev: CGEvent?) { ev?.post(tap: .cghidEventTap) }

// Window bounds are re-resolved per command: fullscreen transitions and
// resizes move/resize the window mid-script, so a startup snapshot would
// post later coordinates against a stale origin (issue #1531).
var lastBounds = windowBounds()
func screenPoint(_ x: Double, _ y: Double) -> CGPoint {
    if let b = windowBounds() { lastBounds = b }
    let win = lastBounds ?? .zero
    return CGPoint(x: win.origin.x + x, y: win.origin.y + y)
}

func mouse(_ type: CGEventType, _ p: CGPoint, _ button: CGMouseButton = .left, clicks: Int64 = 1) {
    guard let ev = CGEvent(mouseEventSource: source, mouseType: type,
                           mouseCursorPosition: p, mouseButton: button) else { return }
    ev.setIntegerValueField(.mouseEventClickState, value: clicks)
    post(ev)
}

let namedKeys: [String: (UInt16, CGEventFlags)] = [
    "return": (36, []), "enter": (36, []), "escape": (53, []), "esc": (53, []),
    "tab": (48, []), "space": (49, []), "delete": (51, []), "backspace": (51, []),
    "left": (123, []), "right": (124, []), "down": (125, []), "up": (126, []),
    "home": (115, []), "end": (119, []), "pageup": (116, []), "pagedown": (121, []),
    "f1": (122, []), "f2": (120, []), "f3": (99, []), "f4": (118, []),
    "f5": (96, []), "f6": (97, []), "f7": (98, []), "f8": (100, []),
    "f9": (101, []), "f10": (109, []), "f11": (103, []), "f12": (111, []),
]

func keyCode(_ ch: String) -> UInt16? {
    switch ch.lowercased() {
    case "a": return 0; case "s": return 1; case "d": return 2; case "f": return 3
    case "h": return 4; case "g": return 5; case "z": return 6; case "x": return 7
    case "c": return 8; case "v": return 9; case "b": return 11; case "q": return 12
    case "w": return 13; case "e": return 14; case "r": return 15; case "y": return 16
    case "t": return 17; case "1": return 18; case "2": return 19; case "3": return 20
    case "4": return 21; case "6": return 22; case "5": return 23; case "9": return 25
    case "7": return 26; case "8": return 28; case "0": return 29; case "o": return 31
    case "u": return 32; case "i": return 34; case "p": return 35; case "l": return 37
    case "j": return 38; case "'": return 39; case "k": return 40; case ";": return 41
    case "\\": return 42; case ",": return 43; case "/": return 44; case "n": return 45
    case "m": return 46; case ".": return 47; case "-": return 27; case "=": return 24
    case "[": return 33; case "]": return 30
    default: return nil
    }
}

func press(_ code: UInt16, _ flags: CGEventFlags = []) {
    guard let down = CGEvent(keyboardEventSource: source, virtualKey: code, keyDown: true),
          let up = CGEvent(keyboardEventSource: source, virtualKey: code, keyDown: false) else { return }
    down.flags = flags
    up.flags = flags
    post(down)
    usleep(30_000)
    post(up)
}

func combo(_ spec: String) {
    var flags: CGEventFlags = []
    var keys: [String] = []
    for part in spec.lowercased().split(separator: "+").map(String.init) {
        switch part {
        case "cmd", "command", "meta": flags.insert(.maskCommand)
        case "shift": flags.insert(.maskShift)
        case "ctrl", "control": flags.insert(.maskControl)
        case "alt", "opt", "option": flags.insert(.maskAlternate)
        default: keys.append(part)
        }
    }
    for k in keys {
        if let named = namedKeys[k] {
            press(named.0, flags.union(named.1))
        } else if k.count == 1, let code = keyCode(String(k)) {
            press(code, flags)
        } else {
            FileHandle.standardError.write("drive.swift: unknown key '\(k)' in '\(spec)'\n".data(using: .utf8)!)
        }
    }
}

var lineNo = 0
for rawLine in text.split(separator: "\n", omittingEmptySubsequences: false) {
    lineNo += 1
    let line = rawLine.trimmingCharacters(in: .whitespaces)
    if line.isEmpty || line.hasPrefix("#") { continue }
    let parts = line.split(separator: " ").map(String.init)
    guard let cmd = parts.first else { continue }
    func num(_ i: Int) -> Double? { parts.count > i ? Double(parts[i]) : nil }
    switch cmd {
    case "wait":
        if let ms = num(1) { usleep(useconds_t(ms * 1000)) }
    case "move", "click", "rclick", "dblclick":
        guard let x = num(1), let y = num(2) else {
            FileHandle.standardError.write("drive.swift:\(lineNo): bad coords '\(line)'\n".data(using: .utf8)!)
            exit(2)
        }
        let p = screenPoint(x, y)
        mouse(.mouseMoved, p)
        usleep(80_000)
        switch cmd {
        case "move": break
        case "click":
            mouse(.leftMouseDown, p); usleep(50_000); mouse(.leftMouseUp, p)
        case "rclick":
            mouse(.rightMouseDown, p, .right); usleep(50_000); mouse(.rightMouseUp, p, .right)
        default:
            mouse(.leftMouseDown, p); usleep(50_000); mouse(.leftMouseUp, p)
            usleep(60_000)
            mouse(.leftMouseDown, p); usleep(50_000); mouse(.leftMouseUp, p)
        }
    case "drag":
        guard let x1 = num(1), let y1 = num(2), let x2 = num(3), let y2 = num(4) else {
            FileHandle.standardError.write("drive.swift:\(lineNo): bad coords '\(line)'\n".data(using: .utf8)!)
            exit(2)
        }
        let from = screenPoint(x1, y1)
        let to = screenPoint(x2, y2)
        let ms = num(5) ?? 300
        mouse(.mouseMoved, from)
        usleep(80_000)
        mouse(.leftMouseDown, from)
        usleep(50_000)
        // Dragged-motion events, not plain moves — tools that distinguish
        // hover from drag (resize rails, split boundaries) need the real
        // leftMouseDragged stream. ~60fps interpolation.
        let steps = max(2, Int(ms / 16))
        for i in 1...steps {
            let t = Double(i) / Double(steps)
            let p = CGPoint(x: from.x + (to.x - from.x) * t,
                            y: from.y + (to.y - from.y) * t)
            mouse(.leftMouseDragged, p)
            usleep(useconds_t(16_000))
        }
        mouse(.leftMouseUp, to)
    case "axfull":
        // Toggle native fullscreen through the window's AXFullScreen
        // attribute — bare executables have no NSMenu, so the
        // ctrl+cmd+F key equivalent has no target (#1474 rN8DH).
        let appAX = AXUIElementCreateApplication(pid)
        var winRef: CFTypeRef?
        let axErr = AXUIElementCopyAttributeValue(appAX, kAXWindowsAttribute as CFString, &winRef)
        guard axErr == .success, let win = (winRef as? [AXUIElement])?.first else {
            FileHandle.standardError.write("drive.swift:\(lineNo): no AX window for pid \(pid) (axErr=\(axErr.rawValue))\n".data(using: .utf8)!)
            exit(2)
        }
        let setErr = AXUIElementSetAttributeValue(win, "AXFullScreen" as CFString, true as CFTypeRef)
        FileHandle.standardError.write("drive.swift: axfull setErr=\(setErr.rawValue)\n".data(using: .utf8)!)
    case "draghold":
        guard let x1 = num(1), let y1 = num(2), let x2 = num(3), let y2 = num(4),
              let holdMs = num(5) else {
            FileHandle.standardError.write("drive.swift:\(lineNo): bad coords '\(line)'\n".data(using: .utf8)!)
            exit(2)
        }
        let from = screenPoint(x1, y1)
        let to = screenPoint(x2, y2)
        let dragMs = num(6) ?? 300
        mouse(.mouseMoved, from)
        usleep(80_000)
        mouse(.leftMouseDown, from)
        usleep(50_000)
        let steps = max(2, Int(dragMs / 16))
        for i in 1...steps {
            let t = Double(i) / Double(steps)
            mouse(.leftMouseDragged, CGPoint(x: from.x + (to.x - from.x) * t,
                                             y: from.y + (to.y - from.y) * t))
            usleep(useconds_t(16_000))
        }
        // Hold the drag at the edge: stationary dragged events keep the
        // gesture alive while the app's auto-scroll timer runs.
        let holdSteps = max(1, Int(holdMs / 50))
        for _ in 0..<holdSteps {
            mouse(.leftMouseDragged, to)
            usleep(useconds_t(50_000))
        }
        mouse(.leftMouseUp, to)
    case "scroll":
        guard let x = num(1), let y = num(2), let dy = num(3) else {
            FileHandle.standardError.write("drive.swift:\(lineNo): bad coords '\(line)'\n".data(using: .utf8)!)
            exit(2)
        }
        let dx = num(4) ?? 0
        let p = screenPoint(x, y)
        mouse(.mouseMoved, p)
        usleep(60_000)
        // Trackpad-shaped gesture: continuous pixel deltas inside a
        // began/changed/ended phase — plain scrollWheelEvent2 posts are
        // dropped by winit without phase info (verified on-device,
        // issue #1603 evidence leg).
        func postScroll(_ dy: Int32, _ phase: UInt64) {
            guard let ev = CGEvent(scrollWheelEvent2Source: source,
                                   units: .pixel, wheelCount: 2,
                                   wheel1: dy, wheel2: 0, wheel3: 0) else { return }
            ev.location = p
            ev.setIntegerValueField(.scrollWheelEventIsContinuous, value: 1)
            ev.setIntegerValueField(.scrollWheelEventScrollPhase, value: Int64(phase))
            ev.setIntegerValueField(.scrollWheelEventMomentumPhase, value: 0)
            post(ev)
        }
        let phaseBegan = UInt64(CGScrollPhase.began.rawValue)
        let phaseChanged = UInt64(CGScrollPhase.changed.rawValue)
        let phaseEnded = UInt64(CGScrollPhase.ended.rawValue)
        var remainingY = dy
        var remainingX = dx
        let step: Double = 10
        var first = true
        while remainingY != 0 || remainingX != 0 {
            let sy = remainingY == 0 ? 0 : (remainingY > 0 ? min(step, remainingY) : max(-step, remainingY))
            let sx = remainingX == 0 ? 0 : (remainingX > 0 ? min(step, remainingX) : max(-step, remainingX))
            remainingY -= sy
            remainingX -= sx
            if first { postScroll(Int32(sy), phaseBegan); first = false }
            else { postScroll(Int32(sy), phaseChanged) }
            _ = sx // horizontal deltas ride wheel2; Y leg is what the
                   // terminal scenarios exercise — post X on the same
                   // event would need wheelCount juggling, keep it simple.
            usleep(useconds_t(8_000))
        }
        postScroll(0, phaseEnded)
    case "key":
        if parts.count > 1 { combo(parts[1]) }
    case "keys":
        if parts.count > 1 { combo(parts.dropFirst().joined(separator: "+")) }
    default:
        FileHandle.standardError.write("drive.swift:\(lineNo): unknown command '\(cmd)'\n".data(using: .utf8)!)
        exit(2)
    }
}
print("drive.swift: done (\(lineNo) lines)")
