import AppKit
import CoreGraphics
import Foundation

// Standard-control capture for osOwnedHue proofs (#1494, #1474): opens
// a plain AppKit window with real content (scroll view + text), lets
// the OS paint the standard traffic-light buttons, captures the
// window, crops the button cluster and reports the modal disc hue.
//
// The unified titlebar material blends with window content, so the
// disc fill tracks whatever sits behind the titlebar. Args 4-6 paint
// a calibrated band there to reproduce stock-app material conditions
// deterministically; on macOS 27.2.1 (26B131) dark mode,
// `headerView 0.399 0.018 0.005` yields disc mode RGB(140,141,143) —
// within 1/255 of the stock-Finder reference RGB(141,142,144).
//
// Usage: swift stdwin.swift <out.png> [dark|light] [material]
//        [topLum topBlueDelta topGreenDelta]
// Prints JSON: {png, clusterPng, sha256, hue, osBuild, appearance,
//               material, active}

let args = CommandLine.arguments
guard args.count >= 2 else {
    FileHandle.standardError.write("usage: stdwin.swift <out.png> [dark|light]\n".data(using: .utf8)!)
    exit(2)
}
let outPath = args[1]
let appearance = args.count > 2 ? args[2] : "dark"
let materialName = args.count > 3 ? args[3] : "headerView"
// Optional 4th arg: luminance (0-1) of a band painted behind the
// titlebar inside the content view. The unified titlebar material
// blends with window content, so this tunes the disc fill the same
// way an app's own header content does — used to reproduce stock-app
// material conditions deterministically.
let topLuminance = args.count > 4 ? Double(args[4]) : nil
// Optional 5th arg: blue-channel offset (-1..1) for the band, used to
// reproduce the slight cool cast stock-app titlebar materials carry.
let topBlueDelta = args.count > 5 ? (Double(args[5]) ?? 0) : 0
// Optional 6th arg: green-channel offset, same purpose as blue.
let topGreenDelta = args.count > 6 ? (Double(args[6]) ?? 0) : 0

let app = NSApplication.shared
app.setActivationPolicy(.regular)
if appearance == "dark" {
    app.appearance = NSAppearance(named: .darkAqua)
} else {
    app.appearance = NSAppearance(named: .aqua)
}

// Frosted header-view material behind the titlebar — what stock apps'
// toolbars actually use. An opaque content view makes the discs track
// the content color (white -> ~246, dark -> ~76); the reference class
// for osOwnedHue proofs is the translucent material (~141 mid-gray).
let vibrancy = NSVisualEffectView(frame: NSRect(x: 0, y: 0, width: 640, height: 420))
vibrancy.material = switch materialName {
case "underWindowBackground": .underWindowBackground
case "popover": .popover
case "menu": .menu
case "sheet": .sheet
case "windowBackground": .windowBackground
case "contentBackground": .contentBackground
default: .headerView
}
vibrancy.blendingMode = .behindWindow
vibrancy.state = .active
let content = NSScrollView(frame: NSRect(x: 0, y: 0, width: 640, height: 420))
content.hasVerticalScroller = true
content.drawsBackground = false
let text = NSTextView(frame: content.bounds)
text.isEditable = false
text.isVerticallyResizable = true
text.textContainer?.widthTracksTextView = true
text.drawsBackground = false
text.string = (1...60).map { "standard control probe line \($0) — real window content for titlebar material" }.joined(separator: "\n")
content.documentView = text
vibrancy.addSubview(content)
if let lum = topLuminance {
    // Band behind the titlebar region only; below it the scroll view
    // keeps real content so the material still has text to sample.
    let band = NSView(frame: NSRect(x: 0, y: vibrancy.bounds.height - 120, width: vibrancy.bounds.width, height: 120))
    band.wantsLayer = true
    let bandColor = (topBlueDelta == 0 && topGreenDelta == 0)
        ? NSColor(white: CGFloat(lum), alpha: 1)
        : NSColor(
            calibratedRed: CGFloat(lum),
            green: CGFloat(min(1, lum + topGreenDelta)),
            blue: CGFloat(min(1, lum + topBlueDelta)),
            alpha: 1
        )
    band.layer?.backgroundColor = bandColor.cgColor
    vibrancy.addSubview(band, positioned: .above, relativeTo: content)
}

let win = NSWindow(
    contentRect: NSRect(x: 200, y: 200, width: 640, height: 420),
    styleMask: [.titled, .closable, .miniaturizable, .resizable, .fullSizeContentView],
    backing: .buffered,
    defer: false
)
win.title = "stdwin"
win.isReleasedWhenClosed = false
if materialName == "classic" {
    // Plain titled window: opaque titlebar material owned by the
    // window server — deterministic disc fill, no backdrop sampling.
    win.styleMask = [.titled, .closable, .miniaturizable, .resizable]
    win.contentView = NSView(frame: NSRect(x: 0, y: 0, width: 640, height: 420))
    win.contentView?.wantsLayer = true
    win.contentView?.layer?.backgroundColor = NSColor.windowBackgroundColor.cgColor
} else {
    // Unified titlebar like Finder/Safari: the bar material blends with
    // the real window content, which is what stock apps' traffic-light
    // discs actually render over. A plain titled window keeps an opaque
    // bar and measures a different (darker) disc fill.
    win.titlebarAppearsTransparent = true
    win.titleVisibility = .hidden
    win.contentView = vibrancy
    // Stock apps show an NSToolbar-backed unified titlebar; the toolbar
    // changes the bar material the discs render over.
    if materialName == "toolbar" {
        let toolbar = NSToolbar(identifier: "stdwin")
        toolbar.displayMode = .iconOnly
        win.toolbar = toolbar
        win.toolbarStyle = .unified
    }
}
win.makeKeyAndOrderFront(nil)
app.activate(ignoringOtherApps: true)
NSRunningApplication.current.activate(options: [.activateAllWindows])

// Let the window server settle: first paint + button material. The
// osOwnedHue contract requires the window to be active at capture
// time, so re-assert activation immediately before the shot.
RunLoop.current.run(until: Date().addingTimeInterval(1.5))
// Poll until the window server reports us active (bounded), then
// re-assert once more immediately before the capture — activation can
// be revoked by a focus change during the settle.
for _ in 0..<40 where !NSRunningApplication.current.isActive {
    RunLoop.current.run(until: Date().addingTimeInterval(0.25))
    app.activate(ignoringOtherApps: true)
    NSRunningApplication.current.activate(options: [.activateAllWindows])
}
app.activate(ignoringOtherApps: true)
NSRunningApplication.current.activate(options: [.activateAllWindows])
RunLoop.current.run(until: Date().addingTimeInterval(0.3))

// Locate our window (largest layer-0 window owned by this pid).
let pid = ProcessInfo.processInfo.processIdentifier
var windowID = CGWindowID(0)
var windowBounds = CGRect.zero
if let list = CGWindowListCopyWindowInfo(.excludeDesktopElements, kCGNullWindowID) as? [[String: Any]] {
    for w in list {
        guard w[kCGWindowOwnerPID as String] as? Int == Int(pid),
              w[kCGWindowLayer as String] as? Int == 0,
              let b = w[kCGWindowBounds as String] as? [String: Any],
              let width = b["Width"] as? Double, let height = b["Height"] as? Double else { continue }
        if width * height > windowBounds.width * windowBounds.height {
            windowID = w[kCGWindowNumber as String] as? CGWindowID ?? 0
            windowBounds = CGRect(x: b["X"] as? Double ?? 0, y: b["Y"] as? Double ?? 0, width: width, height: height)
        }
    }
}
guard windowID != 0 else {
    FileHandle.standardError.write("stdwin: window not found\n".data(using: .utf8)!)
    exit(1)
}

// Capture via screencapture -l (same mechanism as window-shot.swift).
let shot = Process()
shot.executableURL = URL(fileURLWithPath: "/usr/sbin/screencapture")
shot.arguments = ["-o", "-x", "-t", "png", "-l\(windowID)", outPath]
// Active state is sampled at capture time — the osOwnedHue contract
// binds hue to the window being key/active in the shot itself.
let activeAtCapture = NSRunningApplication.current.isActive
try shot.run()
shot.waitUntilExit()
guard shot.terminationStatus == 0,
      let src = CGImageSourceCreateWithURL(URL(fileURLWithPath: outPath) as CFURL, nil),
      let cg = CGImageSourceCreateImageAtIndex(src, 0, nil) else {
    FileHandle.standardError.write("stdwin: capture failed\n".data(using: .utf8)!)
    exit(1)
}

// Decode to a raw top-down RGBA buffer. NSBitmapImageRep.colorAt
// applies its own colorspace conversion that does not match the PNG
// bytes, so pixel probes must read the file's actual samples.
let imgW = cg.width, imgH = cg.height
var buf = [UInt8](repeating: 0, count: imgW * imgH * 4)
let colorSpace = CGColorSpaceCreateDeviceRGB()
guard let ctx = CGContext(
    data: &buf, width: imgW, height: imgH,
    bitsPerComponent: 8, bytesPerRow: imgW * 4,
    space: colorSpace,
    bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue
) else {
    FileHandle.standardError.write("stdwin: bitmap context failed\n".data(using: .utf8)!)
    exit(1)
}
ctx.draw(cg, in: CGRect(x: 0, y: 0, width: imgW, height: imgH))
func pixel(_ x: Int, _ y: Int) -> (Int, Int, Int)? {
    guard x >= 0, y >= 0, x < imgW, y < imgH else { return nil }
    let i = (y * imgW + x) * 4
    return (Int(buf[i]), Int(buf[i + 1]), Int(buf[i + 2]))
}

// Locate the three traffic-light discs: scan the top-left strip for
// blobs of non-background pixels, keep the three leftmost clusters,
// then take each disc interior's modal color and average them. The
// modal-dominant color of the whole strip is the titlebar material,
// not the disc fill — discs must be isolated first.
let scale = imgW / Int(windowBounds.width)

// Titlebar background = modal color of a material-only region on the
// right side of the strip — the top rows carry a lighter window-edge
// highlight and the left side carries the discs.
var bgCounts: [String: Int] = [:]
for y in stride(from: 10 * scale, to: 22 * scale, by: 2) {
    for x in stride(from: imgW * 7 / 10, to: imgW - 8, by: 4) {
        if let (r, g, b) = pixel(x, y) { bgCounts["\(r),\(g),\(b)", default: 0] += 1 }
    }
}
let bgKey = bgCounts.max { $0.value < $1.value }?.key ?? ""
let bgParts = bgKey.split(separator: ",").compactMap { Int($0) }
let bgRGB = bgParts.count == 3 ? (bgParts[0], bgParts[1], bgParts[2]) : (0, 0, 0)
func isBackground(_ p: (Int, Int, Int)) -> Bool {
    p == bgRGB
}
// Disc-fill candidates: far enough from the titlebar material that
// material noise cannot pass, but inside the luminance band that
// excludes symbol glyphs and specular edge pixels.
func isDiscPixel(_ p: (Int, Int, Int)) -> Bool {
    guard !isBackground(p) else { return false }
    let lum = (p.0 + p.1 + p.2) / 3
    guard lum > 90, lum < 210 else { return false }
    return max(abs(p.0 - bgRGB.0), abs(p.1 - bgRGB.1), abs(p.2 - bgRGB.2)) > 12
}

// Column-run clustering over the titlebar strip only — content below
// ~26pt is uniform band and would merge every column into one cluster.
let stripTop = 8 * scale, stripBottom = min(32 * scale, 26 * scale)
var colHasInk = [Bool](repeating: false, count: imgW)
for x in 0..<imgW {
    for y in stride(from: stripTop, to: stripBottom, by: 2) {
        if let p = pixel(x, y), isDiscPixel(p) { colHasInk[x] = true; break }
    }
}
var clusters: [(Int, Int)] = []
var runStart: Int? = nil
for x in 0..<imgW {
    if colHasInk[x] && runStart == nil { runStart = x }
    if !colHasInk[x], let s = runStart {
        if x - s >= 8 * scale / 2 { clusters.append((s, x)) }
        runStart = nil
    }
}
if let s = runStart { clusters.append((s, imgW)) }
// Keep clusters fully inside the left 140pt (the button group).
let buttonClusters = clusters.filter { $0.0 < 140 * scale && $0.1 < 140 * scale }.prefix(3)

var discModes: [(Int, Int, Int)] = []
for (x0, x1) in buttonClusters {
    // Disc interior = non-background pixels in the cluster bbox whose
    // luminance sits in the disc-fill band; symbol glyphs and edge
    // anti-aliasing fall outside it. Median per channel matches the
    // measurement used for product disc probes.
    // Tighten to the rows carrying disc ink so content below the
    // titlebar cannot pollute the median.
    // Cap at ~26pt: below that the content band starts and would be
    // mistaken for disc ink.
    let probeBottom = min(stripBottom, 26 * scale)
    var inkTop = probeBottom, inkBottom = stripTop
    for y in stripTop..<probeBottom {
        for x in x0..<x1 {
            if let p = pixel(x, y), isDiscPixel(p) { inkTop = min(inkTop, y); inkBottom = max(inkBottom, y); break }
        }
    }
    guard inkBottom > inkTop else { continue }
    var counts: [String: (Int, Int, Int, Int)] = [:]
    for y in inkTop...inkBottom {
        for x in x0..<x1 {
            guard let p = pixel(x, y), isDiscPixel(p) else { continue }
            let key = "\(p.0),\(p.1),\(p.2)"
            let e = counts[key] ?? (p.0, p.1, p.2, 0)
            counts[key] = (e.0, e.1, e.2, e.3 + 1)
        }
    }
    guard let m = counts.max(by: { $0.value.3 < $1.value.3 })?.value else { continue }
    discModes.append((m.0, m.1, m.2))
}
let hue: [Int] = discModes.isEmpty ? [] : [
    discModes.map(\.0).reduce(0, +) / discModes.count,
    discModes.map(\.1).reduce(0, +) / discModes.count,
    discModes.map(\.2).reduce(0, +) / discModes.count,
]

// Crop the cluster region (x 4..110pt, y 0..30pt) for committing.
let cropRect = NSRect(x: CGFloat(4 * scale), y: 0, width: CGFloat(106 * scale), height: CGFloat(30 * scale))
if let cropped = cg.cropping(to: cropRect) {
    let out = NSBitmapImageRep(cgImage: cropped)
    if let data = out.representation(using: .png, properties: [:]) {
        try? data.write(to: URL(fileURLWithPath: outPath + ".cluster.png"))
    }
}

let build = (try? String(contentsOfFile: "/System/Library/CoreServices/SystemVersion.plist", encoding: .utf8))
    .flatMap { try? PropertyListSerialization.propertyList(from: $0.data(using: .utf8)!, format: nil) as? [String: Any] }
    .flatMap { $0["ProductBuildVersion"] as? String } ?? ""
var digest = ""
let shaProc = Process()
shaProc.executableURL = URL(fileURLWithPath: "/usr/bin/shasum")
shaProc.arguments = ["-a", "256", outPath]
let shaPipe = Pipe()
shaProc.standardOutput = shaPipe
try? shaProc.run()
shaProc.waitUntilExit()
digest = String(decoding: shaPipe.fileHandleForReading.readDataToEndOfFile(), as: UTF8.self)
    .split(separator: " ").first.map(String.init) ?? ""

let json: [String: Any] = [
    "png": outPath,
    "clusterPng": outPath + ".cluster.png",
    "sha256": digest,
    "hue": hue,
    "osBuild": build,
    "appearance": appearance,
    "material": materialName,
    "active": activeAtCapture,
]
if let data = try? JSONSerialization.data(withJSONObject: json, options: [.prettyPrinted, .sortedKeys]) {
    print(String(decoding: data, as: UTF8.self))
}
