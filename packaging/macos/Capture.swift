// Keep the system picker, including window mode, multiple displays and Escape.
// Only a rectangular selection with matching metadata can be cleaned for OCR.
import AppKit
import ScreenCaptureKit

@main
struct Capture {
    static let workspace = NSWorkspace.shared

    static func main() async {
        guard CommandLine.arguments.count == 2 else { exit(64) }
        let file = URL(fileURLWithPath: CommandLine.arguments[1])
        let pid = workspace.frontmostApplication?.processIdentifier
        let before = floatingWindows()
        let picker = Process()
        picker.executableURL = URL(fileURLWithPath: "/usr/sbin/screencapture")
        picker.arguments = ["-i", "-x", "-t", "png", file.path]
        do { try picker.run() } catch { exit(1) }
        picker.waitUntilExit()
        guard picker.terminationStatus == 0 else { exit(picker.terminationStatus) }
        guard let pid, pid == workspace.frontmostApplication?.processIdentifier,
              let rect = selectedRegion(file) else { return }
        let caret = insertionPoint(pid)
        let after = floatingWindows()
        let moved = after.keys.filter { id in
            guard let old = before[id], let new = after[id] else { return false }
            return old.origin != new.origin && old.union(new).insetBy(dx: -100, dy: -100).intersects(rect)
        }
        guard !moved.isEmpty || caret != nil,
              let data = try? Data(contentsOf: file),
              let original = NSBitmapImageRep(data: data),
              original.pixelsWide * original.pixelsHigh <= 16_000_000 else { return }

        var image = original
        if !moved.isEmpty, let clean = try? await recapture(rect, excluding: moved, original: original),
           pid == workspace.frontmostApplication?.processIdentifier, sameScene(original, clean) {
            image = clean
        }
        let erased = caret.map { removeCaret($0, from: image, region: rect) } ?? false
        if image !== original || erased, let png = image.representation(using: .png, properties: [:]) {
            try? png.write(to: file, options: .atomic)
        }
    }

    static func selectedRegion(_ file: URL) -> CGRect? {
        func attribute(_ key: String) -> Any? {
            var bytes = [UInt8](repeating: 0, count: 512)
            let size = getxattr(file.path, "com.apple.metadata:kMDItemScreenCapture" + key, &bytes, 512, 0, 0)
            guard size > 0 else { return nil }
            return try? PropertyListSerialization.propertyList(from: Data(bytes.prefix(size)), format: nil)
        }
        guard attribute("Type") as? String == "selection",
              let r = attribute("GlobalRect") as? [Double], r.count == 4,
              r.allSatisfy({ $0.isFinite }), r[2] > 0, r[3] > 0 else { return nil }
        return CGRect(x: r[0], y: r[1], width: r[2], height: r[3])
    }

    // Follow only small, moving pointer overlays at the very top of the window
    // stack. Normal application windows, menus and static panels stay visible.
    static func floatingWindows() -> [CGWindowID: CGRect] {
        let list = CGWindowListCopyWindowInfo([.optionOnScreenOnly, .excludeDesktopElements], kCGNullWindowID)
        var result: [CGWindowID: CGRect] = [:]
        let maxLevel = CGWindowLevelForKey(.maximumWindow)
        for info in list as? [[String: Any]] ?? [] {
            guard let level = info[kCGWindowLayer as String] as? Int32,
                  (maxLevel - 16 ... maxLevel - 2).contains(level),
                  let id = info[kCGWindowNumber as String] as? CGWindowID,
                  let bounds = info[kCGWindowBounds as String] as? NSDictionary,
                  let frame = CGRect(dictionaryRepresentation: bounds),
                  frame.width <= 256, frame.height <= 256 else { continue }
            result[id] = frame
        }
        return result
    }

    static func recapture(_ rect: CGRect, excluding ids: [CGWindowID],
                          original: NSBitmapImageRep) async throws -> NSBitmapImageRep? {
        guard CGPreflightScreenCaptureAccess() else { return nil }
        let content = try await SCShareableContent.excludingDesktopWindows(false, onScreenWindowsOnly: true)
        let moving = content.windows.filter { ids.contains($0.windowID) }
        guard !moving.isEmpty, let display = content.displays.first(where: { $0.frame.contains(rect) }) else { return nil }
        let filter = SCContentFilter(display: display, excludingWindows: moving)
        let config = SCStreamConfiguration()
        config.width = original.pixelsWide
        config.height = original.pixelsHigh
        config.showsCursor = false
        config.sourceRect = rect.offsetBy(dx: -display.frame.minX, dy: -display.frame.minY)
        let pixels = try await SCScreenshotManager.captureImage(contentFilter: filter, configuration: config)
        return NSBitmapImageRep(cgImage: pixels)
    }

    // Discard a second frame if content changed while the picker closed.
    static func sameScene(_ a: NSBitmapImageRep, _ b: NSBitmapImageRep) -> Bool {
        guard a.pixelsWide == b.pixelsWide, a.pixelsHigh == b.pixelsHigh else { return false }
        var changed = 0
        for i in 0..<24 {
            for j in 0..<12 {
                let x = (i * 2 + 1) * a.pixelsWide / 48
                let y = (j * 2 + 1) * a.pixelsHigh / 24
                guard let l = a.colorAt(x: x, y: y)?.usingColorSpace(.sRGB),
                      let r = b.colorAt(x: x, y: y)?.usingColorSpace(.sRGB) else { return false }
                if abs(l.brightnessComponent - r.brightnessComponent) > 0.12 { changed += 1 }
            }
        }
        return changed < 40
    }

    // No field content is read. A collapsed selection must identify the caret.
    static func insertionPoint(_ pid: pid_t) -> CGRect? {
        guard AXIsProcessTrusted() else { return nil }
        let app = AXUIElementCreateApplication(pid)
        AXUIElementSetMessagingTimeout(app, 0.05)
        var obj: CFTypeRef?
        guard AXUIElementCopyAttributeValue(app, kAXFocusedUIElementAttribute as CFString, &obj) == .success,
              let obj, CFGetTypeID(obj) == AXUIElementGetTypeID() else { return nil }
        let field = obj as! AXUIElement
        var value: CFTypeRef?
        var range = CFRange()
        var bounds: CFTypeRef?
        var rect = CGRect.zero
        guard AXUIElementCopyAttributeValue(field, kAXSelectedTextRangeAttribute as CFString, &value) == .success,
              let value, CFGetTypeID(value) == AXValueGetTypeID(),
              AXValueGetValue(value as! AXValue, .cfRange, &range), range.length == 0,
              AXUIElementCopyParameterizedAttributeValue(field, kAXBoundsForRangeParameterizedAttribute as CFString,
                                                         value, &bounds) == .success,
              let bounds, CFGetTypeID(bounds) == AXValueGetTypeID(),
              AXValueGetValue(bounds as! AXValue, .cgRect, &rect),
              rect.minX.isFinite, rect.minY.isFinite, rect.width <= 2, (8...120).contains(rect.height) else { return nil }
        return rect
    }

    // A blinking accent-coloured insertion point spans the entire line box.
    // Never remove a character by guessing from the recognized string.
    static func removeCaret(_ caret: CGRect, from image: NSBitmapImageRep, region: CGRect) -> Bool {
        let sx = CGFloat(image.pixelsWide) / region.width
        let sy = CGFloat(image.pixelsHigh) / region.height
        let x = Int(((caret.minX - region.minX) * sx).rounded())
        let h = Int((caret.height * sy).rounded())
        let half = Int(sx.rounded())
        guard half > 0, half <= 4, x > half + 1, x + half + 1 < image.pixelsWide, h >= 8 else { return false }
        // NSTextView can report the preceding line for a zero-length range.
        for yOrigin in [caret.minY, caret.maxY] {
            let y = Int(((yOrigin - region.minY) * sy).rounded())
            guard y >= 0, y + h <= image.pixelsHigh else { continue }
            let rows = (y + 2)..<(y + h - 2)
            guard rows.allSatisfy({ row in
                guard let ink = image.colorAt(x: x, y: row)?.usingColorSpace(.sRGB),
                      let edge = image.colorAt(x: x - half - 2, y: row)?.usingColorSpace(.sRGB) else { return false }
                return ink.saturationComponent > 0.055 && edge.saturationComponent < 0.04
                    && abs(ink.greenComponent - edge.greenComponent) + abs(ink.redComponent - edge.redComponent) > 0.13
            }) else { continue }
            for row in y..<(y + h) {
                guard let background = image.colorAt(x: x - half - 2, y: row) else { continue }
                for column in (x - half - 1)...(x + half) {
                    if let color = image.colorAt(x: column, y: row)?.usingColorSpace(.sRGB), color.saturationComponent > 0.02 {
                        image.setColor(background, atX: column, y: row)
                    }
                }
            }
            return true
        }
        return false
    }
}
