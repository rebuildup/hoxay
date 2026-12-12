// Prints the CGWindowID of the herdr-ui window owned by the given PID
// (layer 0, on-screen). Used by capture-gpui-states.ts for
// occlusion-proof `screencapture -l`.
// Usage: swift gpui-window-id.swift <pid>
import CoreGraphics
import Foundation

guard CommandLine.arguments.count > 1, let pid = Int(CommandLine.arguments[1]) else {
  FileHandle.standardError.write("usage: gpui-window-id.swift <pid>\n".data(using: .utf8)!)
  exit(2)
}
let list = CGWindowListCopyWindowInfo(
  [.optionOnScreenOnly, .excludeDesktopElements], kCGNullWindowID
) as! [[String: Any]]
for w in list {
  guard (w["kCGWindowOwnerPID"] as? Int) == pid,
    (w["kCGWindowLayer"] as? Int) == 0,
    let id = w["kCGWindowNumber"] as? Int
  else { continue }
  print(id)
}
