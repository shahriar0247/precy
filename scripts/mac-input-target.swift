// Dedicated live-input fixture. Records event counts, never characters or text.
import AppKit
import CoreGraphics

final class Target: NSView {
    var counts: [String: Int] = [:]
    override var acceptsFirstResponder: Bool { true }
    func count(_ event: String) { counts[event, default: 0] += 1 }
    override func mouseDown(with event: NSEvent) { count("mouse_down"); if event.modifierFlags.contains(.shift) { count("shift_mouse_down") } }
    override func mouseUp(with event: NSEvent) { count("mouse_up") }
    override func mouseDragged(with event: NSEvent) { count("drag") }
    override func scrollWheel(with event: NSEvent) { count("scroll") }
    override func keyDown(with event: NSEvent) { if event.keyCode == 0 { count("test_key_down") } }
    override func keyUp(with event: NSEvent) { if event.keyCode == 0 { count("test_key_up") } }
    override func draw(_ dirtyRect: NSRect) {
        NSColor(calibratedRed: 0.09, green: 0.2, blue: 0.16, alpha: 1).setFill()
        bounds.fill()
        let text = "Precy input test\nTesting click, drag, scroll and key release.\nThis window closes automatically."
        text.draw(in: bounds.insetBy(dx: 40, dy: 50), withAttributes: [.foregroundColor: NSColor.white, .font: NSFont.systemFont(ofSize: 24)])
    }
}

let app = NSApplication.shared
app.setActivationPolicy(.regular)
let path = CommandLine.arguments[1]
let window = NSWindow(contentRect: NSRect(x: 200, y: 200, width: 800, height: 600), styleMask: [.titled], backing: .buffered, defer: false)
window.title = "Precy input test"
let target = Target(frame: window.contentView!.bounds)
window.contentView = target
window.makeKeyAndOrderFront(nil)
window.makeFirstResponder(target)
app.activate(ignoringOtherApps: true)
let height = NSScreen.screens[0].frame.height
func save(_ value: [String: Any]) {
    if let data = try? JSONSerialization.data(withJSONObject: value, options: [.sortedKeys]) {
        try? data.write(to: URL(fileURLWithPath: path), options: .atomic)
    }
}
// Let the user's window manager finish tiling before publishing coordinates.
Timer.scheduledTimer(withTimeInterval: 1.5, repeats: false) { _ in
    let center = window.convertPoint(toScreen: NSPoint(x: target.bounds.midX, y: target.bounds.midY))
    save(["ready": true, "x": Int(center.x), "y": Int(height-center.y)])
}
Timer.scheduledTimer(withTimeInterval: 14, repeats: false) { _ in
    let keyHeld = CGEventSource.keyState(.combinedSessionState, key: 0)
    let buttonHeld = CGEventSource.buttonState(.combinedSessionState, button: .left)
    let passed = ["mouse_down", "mouse_up", "drag", "scroll", "shift_mouse_down"].allSatisfy { target.counts[$0, default: 0] > 0 }
        && target.counts["test_key_down", default: 0] >= 2
        && target.counts["test_key_up", default: 0] >= 2 && !keyHeld && !buttonHeld
    save(["passed": passed, "counts": target.counts, "key_held": keyHeld, "button_held": buttonHeld])
    app.terminate(nil)
}
app.run()
