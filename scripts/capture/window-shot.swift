import AppKit
import CoreGraphics
import Foundation

struct Window: Encodable {
    let width: Double
    let height: Double
    let onscreen: Bool
    let active: Bool
}

struct Observation: Encodable {
    let before: Window
    let after: Window
}

func observe(_ id: CGWindowID, owner pid: Int) -> Window? {
    guard let windows = CGWindowListCopyWindowInfo(.optionIncludingWindow, id) as? [[String: Any]],
          let w = windows.first(where: { $0[kCGWindowNumber as String] as? UInt32 == id }),
          w[kCGWindowOwnerPID as String] as? Int == pid,
          w[kCGWindowLayer as String] as? Int == 0,
          let bounds = w[kCGWindowBounds as String] as? [String: Any],
          let width = bounds["Width"] as? Double, let height = bounds["Height"] as? Double,
          width > 0, height > 0
    else { return nil }
    let active = NSRunningApplication(processIdentifier: pid_t(pid))?.isActive == true
    return Window(width: width, height: height,
                  onscreen: w[kCGWindowIsOnscreen as String] as? Bool == true, active: active)
}

guard CommandLine.arguments.count == 4,
      let pid = Int(CommandLine.arguments[1]),
      let id = CGWindowID(CommandLine.arguments[2]),
      let before = observe(id, owner: pid)
else { exit(2) }

let capture = Process()
capture.executableURL = URL(fileURLWithPath: "/usr/bin/env")
capture.arguments = ["screencapture", "-o", "-x", "-t", "png", "-l\(id)", CommandLine.arguments[3]]
try capture.run()
capture.waitUntilExit()
guard capture.terminationStatus == 0, let after = observe(id, owner: pid) else { exit(1) }
print(String(decoding: try JSONEncoder().encode(Observation(before: before, after: after)), as: UTF8.self))
