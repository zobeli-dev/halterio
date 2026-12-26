// Synthetic input for scripts/perf-bench.mjs: scroll-wheel and mouse-move
// events aimed at one process's main window. Needs
// Accessibility access. Usage:
//   macos-perf-input PID scroll DY COUNT INTERVAL_MS
//   macos-perf-input PID hover COUNT INTERVAL_MS
//   macos-perf-input PID bounds
import Cocoa
import ApplicationServices

func fail(_ message: String) -> Never {
    fputs("\(message)\n", stderr)
    exit(1)
}

let args = CommandLine.arguments
guard args.count >= 3, let pid = Int32(args[1]) else { fail("Usage: macos-perf-input PID scroll|hover|bounds ...") }
guard AXIsProcessTrusted() else { fail("Accessibility access is required") }
let rows = CGWindowListCopyWindowInfo([.optionOnScreenOnly, .excludeDesktopElements], kCGNullWindowID) as? [[String: Any]] ?? []
guard let row = rows.first(where: { ($0[kCGWindowOwnerPID as String] as? Int32) == pid
    && ($0[kCGWindowLayer as String] as? Int) == 0 }),
      let raw = row[kCGWindowBounds as String] as? NSDictionary,
      let bounds = CGRect(dictionaryRepresentation: raw) else { fail("No on-screen window for \(pid)") }

func sleepMs(_ ms: Double) { Thread.sleep(forTimeInterval: ms / 1000) }

switch args[2] {
case "bounds":
    let number = row[kCGWindowNumber as String] as? Int ?? 0
    print("\(number) \(Int(bounds.minX)) \(Int(bounds.minY)) \(Int(bounds.width)) \(Int(bounds.height))")
case "scroll":
    guard args.count == 6, let dy = Int32(args[3]), let count = Int(args[4]), let interval = Double(args[5]) else {
        fail("Usage: macos-perf-input PID scroll DY COUNT INTERVAL_MS")
    }
    // Transcript column: right of the sidebar, above the composer.
    let point = CGPoint(x: bounds.minX + bounds.width * 0.62, y: bounds.minY + bounds.height * 0.45)
    for _ in 0..<count {
        guard let event = CGEvent(scrollWheelEvent2Source: nil, units: .pixel, wheelCount: 1,
                                  wheel1: dy, wheel2: 0, wheel3: 0) else { fail("Could not create scroll event") }
        event.location = point
        // Scroll events posted to a pid never reach the view under the
        // pointer; the session tap routes them like a real wheel. The driver
        // keeps the profiled window frontmost.
        event.post(tap: .cgSessionEventTap)
        sleepMs(interval)
    }
case "hover":
    guard args.count == 5, let count = Int(args[3]), let interval = Double(args[4]) else {
        fail("Usage: macos-perf-input PID hover COUNT INTERVAL_MS")
    }
    // Sweep down and back up the sidebar rows.
    let x = bounds.minX + 120
    for index in 0..<count {
        let phase = Double(index % 60) / 30
        let t = phase <= 1 ? phase : 2 - phase
        let point = CGPoint(x: x, y: bounds.minY + 90 + t * (bounds.height - 260))
        guard let event = CGEvent(mouseEventSource: nil, mouseType: .mouseMoved,
                                  mouseCursorPosition: point, mouseButton: .left) else { fail("Could not create move event") }
        event.postToPid(pid)
        sleepMs(interval)
    }
default:
    fail("Unknown command \(args[2])")
}
