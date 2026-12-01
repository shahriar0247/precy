// Generated moving pattern for capture benchmarks; never reads user content.
import AppKit
final class Pattern: NSView {
    let began = ProcessInfo.processInfo.systemUptime
    override var acceptsFirstResponder: Bool { true }
    override func keyDown(with event: NSEvent) { if event.keyCode == 53 { NSApplication.shared.terminate(nil) } }
    override func draw(_ dirtyRect: NSRect) {
        NSColor(calibratedWhite: 0.08, alpha: 1).setFill(); bounds.fill()
        let elapsed = ProcessInfo.processInfo.systemUptime-began
        let phase = elapsed.truncatingRemainder(dividingBy: 4)/4
        NSColor.systemMint.setFill()
        NSRect(x: bounds.width*phase, y: 0, width: 80, height: bounds.height).fill()
        let text = String(format: "Precy generated video test · %.3f s\nEscape closes this window. Automatically closes after 45 seconds.", elapsed)
        text.draw(in: bounds.insetBy(dx: 100, dy: 100), withAttributes: [.foregroundColor:NSColor.white, .font:NSFont.monospacedSystemFont(ofSize:28,weight:.medium)])
    }
}
let app=NSApplication.shared
app.setActivationPolicy(.regular)
let screen=NSScreen.main!
let window=NSWindow(contentRect:screen.frame,styleMask:[.borderless],backing:.buffered,defer:false)
let pattern=Pattern(frame:NSRect(origin:.zero,size:screen.frame.size))
window.contentView=pattern
window.makeKeyAndOrderFront(nil);window.makeFirstResponder(pattern);app.activate(ignoringOtherApps:true)
Timer.scheduledTimer(withTimeInterval:1.0/144.0,repeats:true){_ in pattern.needsDisplay=true}
Timer.scheduledTimer(withTimeInterval:45,repeats:false){_ in app.terminate(nil)}
app.run()
