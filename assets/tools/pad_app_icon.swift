import AppKit
// swift assets/tools/pad_app_icon.swift <in.png> <out.png>: the icon body at 824px centred on a transparent 1024 canvas (macOS app icon grid)
let a = CommandLine.arguments
let src = NSImage(contentsOfFile: a[1])!
let size = 1024, body = 824, off = (size - body) / 2
let rep = NSBitmapImageRep(bitmapDataPlanes: nil, pixelsWide: size, pixelsHigh: size, bitsPerSample: 8, samplesPerPixel: 4, hasAlpha: true, isPlanar: false, colorSpaceName: .deviceRGB, bytesPerRow: 0, bitsPerPixel: 0)!
NSGraphicsContext.saveGraphicsState()
NSGraphicsContext.current = NSGraphicsContext(bitmapImageRep: rep)
NSColor.clear.set()
NSRect(x: 0, y: 0, width: size, height: size).fill()
src.draw(in: NSRect(x: off, y: off, width: body, height: body), from: .zero, operation: .sourceOver, fraction: 1)
NSGraphicsContext.restoreGraphicsState()
try! rep.representation(using: .png, properties: [:])!.write(to: URL(fileURLWithPath: a[2]))
