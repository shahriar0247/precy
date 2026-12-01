// Non-personal scene for documentation screenshots of the real display stream.
import AppKit
final class SceneWindow: NSWindow { override var canBecomeKey: Bool { true } }
final class Scene: NSView {
    let began = ProcessInfo.processInfo.systemUptime
    override var acceptsFirstResponder: Bool { true }
    override func keyDown(with event: NSEvent) { if event.keyCode == 53 { NSApplication.shared.terminate(nil) } }
    func text(_ value: String, _ x: CGFloat, _ y: CGFloat, _ size: CGFloat, _ color: NSColor, bold: Bool = false) {
        value.draw(at:NSPoint(x:x,y:y),withAttributes:[.font:bold ? NSFont.systemFont(ofSize:size,weight:.semibold):NSFont.systemFont(ofSize:size),.foregroundColor:color])
    }
    override func draw(_ dirtyRect: NSRect) {
        NSGradient(starting:NSColor(srgbRed:0.045,green:0.08,blue:0.10,alpha:1),ending:NSColor(srgbRed:0.09,green:0.18,blue:0.19,alpha:1))!.draw(in:bounds,angle:25)
        let mint=NSColor(srgbRed:0.56,green:0.88,blue:0.74,alpha:1)
        let muted=NSColor(srgbRed:0.54,green:0.66,blue:0.68,alpha:1)
        let x=bounds.width*0.12, top=bounds.height*0.73
        text("PRECY  /  LIVE FROM macOS",x,top+120,20,mint,bold:true)
        text("Your other computer,",x,top,58,.white,bold:true)
        text("right here.",x,top-76,58,.white,bold:true)
        text("A real display. Streamed over your LAN.",x,top-145,25,muted)
        let y=bounds.height*0.18,w=bounds.width*0.23,h=bounds.height*0.23
        for index in 0..<3 {
            let rect=NSRect(x:x+CGFloat(index)*(w+32),y:y,width:w,height:h)
            NSColor(srgbRed:0.08,green:0.13,blue:0.15,alpha:1).setFill()
            let box=NSBezierPath(roundedRect:rect,xRadius:18,yRadius:18);box.fill()
            (index==1 ? mint : muted.withAlphaComponent(0.35)).setStroke();box.lineWidth=2;box.stroke()
            text(["Linux","macOS","Windows"][index],rect.minX+28,rect.maxY-56,23,index==1 ? mint : .white,bold:true)
            text(["Your keyboard & mouse","This shared physical display","A growing workspace"][index],rect.minX+28,rect.minY+28,15,muted)
            let phase=CGFloat((ProcessInfo.processInfo.systemUptime-began).truncatingRemainder(dividingBy:4)/4)
            mint.withAlphaComponent(0.4).setFill();NSRect(x:rect.minX+28,y:rect.midY,width:(rect.width-56)*phase,height:3).fill()
        }
        text("Generated documentation scene · no personal desktop content · closes after 35 seconds",x,46,15,muted)
    }
}
let app=NSApplication.shared
app.setActivationPolicy(.accessory)
let screen=NSScreen.main!
let window=SceneWindow(contentRect:screen.frame,styleMask:[.borderless],backing:.buffered,defer:false)
window.level = .screenSaver
let scene=Scene(frame:NSRect(origin:.zero,size:screen.frame.size))
window.contentView=scene;window.makeKeyAndOrderFront(nil);window.makeFirstResponder(scene);app.activate(ignoringOtherApps:true)
Timer.scheduledTimer(withTimeInterval:1.0/30.0,repeats:true){_ in scene.needsDisplay=true}
Timer.scheduledTimer(withTimeInterval:35,repeats:false){_ in app.terminate(nil)}
app.run()
