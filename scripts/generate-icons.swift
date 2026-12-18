#!/usr/bin/env swift
// Rebuild platform raster icons from the same geometry as assets/cinlum.svg.
// Run on macOS: swift scripts/generate-icons.swift
import AppKit

let root = URL(fileURLWithPath: FileManager.default.currentDirectoryPath)
let fm = FileManager.default
let markColor = NSColor(srgbRed: 99/255, green: 229/255, blue: 232/255, alpha: 1)
let background = NSColor(srgbRed: 17/255, green: 24/255, blue: 33/255, alpha: 1)

func mark() -> NSBezierPath {
    let path = NSBezierPath()
    path.move(to: NSPoint(x: 411, y: 164))
    path.curve(to: NSPoint(x: 169, y: 99), controlPoint1: NSPoint(x: 362, y: 84), controlPoint2: NSPoint(x: 256, y: 50))
    path.curve(to: NSPoint(x: 102, y: 341), controlPoint1: NSPoint(x: 82, y: 148), controlPoint2: NSPoint(x: 53, y: 254))
    path.curve(to: NSPoint(x: 344, y: 408), controlPoint1: NSPoint(x: 151, y: 428), controlPoint2: NSPoint(x: 257, y: 457))
    path.curve(to: NSPoint(x: 412, y: 345), controlPoint1: NSPoint(x: 372, y: 393), controlPoint2: NSPoint(x: 395, y: 371))
    func quad(_ c: NSPoint, _ end: NSPoint) {
        let start = path.currentPoint
        path.curve(to: end,
                   controlPoint1: NSPoint(x: start.x + (c.x-start.x)*2/3, y: start.y+(c.y-start.y)*2/3),
                   controlPoint2: NSPoint(x: end.x+(c.x-end.x)*2/3, y: end.y+(c.y-end.y)*2/3))
    }
    quad(NSPoint(x: 425, y: 326), NSPoint(x: 404, y: 313))
    path.line(to: NSPoint(x: 350, y: 279))
    quad(NSPoint(x: 336, y: 270), NSPoint(x: 322, y: 279))
    path.line(to: NSPoint(x: 232, y: 337))
    quad(NSPoint(x: 212, y: 350), NSPoint(x: 212, y: 326))
    path.line(to: NSPoint(x: 212, y: 186))
    quad(NSPoint(x: 212, y: 162), NSPoint(x: 232, y: 175))
    path.line(to: NSPoint(x: 323, y: 233))
    quad(NSPoint(x: 337, y: 242), NSPoint(x: 352, y: 233))
    path.line(to: NSPoint(x: 404, y: 200))
    quad(NSPoint(x: 425, y: 186), NSPoint(x: 411, y: 164))
    path.close()
    return path
}

func render(_ relative: String, width: Int, height: Int, mode: String) throws {
    let bitmap = NSBitmapImageRep(bitmapDataPlanes: nil, pixelsWide: width, pixelsHigh: height,
        bitsPerSample: 8, samplesPerPixel: 4, hasAlpha: true, isPlanar: false,
        colorSpaceName: .deviceRGB, bytesPerRow: 0, bitsPerPixel: 0)!
    let context = NSGraphicsContext(bitmapImageRep: bitmap)!
    NSGraphicsContext.saveGraphicsState()
    NSGraphicsContext.current = context
    let rect = NSRect(x: 0, y: 0, width: width, height: height)
    if mode != "mark" && mode != "front" {
        background.setFill()
        if mode == "mac" {
            NSBezierPath(roundedRect: rect.insetBy(dx: CGFloat(width)*0.035, dy: CGFloat(height)*0.035),
                         xRadius: CGFloat(width)*0.2, yRadius: CGFloat(height)*0.2).fill()
        } else {
            NSBezierPath(rect: rect).fill()
        }
    }
    if mode != "back" {
        let side = CGFloat(min(width, height)) * (mode == "front" ? 0.84 : 1)
        context.cgContext.translateBy(x: (CGFloat(width)-side)/2, y: (CGFloat(height)+side)/2)
        context.cgContext.scaleBy(x: side/512, y: -side/512)
        markColor.setFill()
        mark().fill()
    }
    NSGraphicsContext.restoreGraphicsState()
    let destination = root.appendingPathComponent(relative)
    try fm.createDirectory(at: destination.deletingLastPathComponent(), withIntermediateDirectories: true)
    try bitmap.representation(using: .png, properties: [:])!.write(to: destination)
    print(relative)
}
try render("assets/cinlum.png", width: 1024, height: 1024, mode: "mac")

// PNG-backed ICO entries keep the exact rendered logo and support Windows shell
// sizes from 16 to 256 px. Resource ID 1 is assigned by the desktop build script.
func writeWindowsIcon() throws {
    let source = NSImage(contentsOf: root.appendingPathComponent("assets/cinlum.png"))!
    let sizes = [16, 24, 32, 48, 64, 128, 256]
    var pngs: [Data] = []
    for size in sizes {
        let bitmap = NSBitmapImageRep(bitmapDataPlanes: nil, pixelsWide: size, pixelsHigh: size,
            bitsPerSample: 8, samplesPerPixel: 4, hasAlpha: true, isPlanar: false,
            colorSpaceName: .deviceRGB, bytesPerRow: 0, bitsPerPixel: 0)!
        NSGraphicsContext.saveGraphicsState()
        let context = NSGraphicsContext(bitmapImageRep: bitmap)!
        context.imageInterpolation = .high
        NSGraphicsContext.current = context
        source.draw(in: NSRect(x: 0, y: 0, width: size, height: size))
        NSGraphicsContext.restoreGraphicsState()
        pngs.append(bitmap.representation(using: .png, properties: [:])!)
    }
    var output = Data()
    func appendLE<T: FixedWidthInteger>(_ value: T) {
        var value = value.littleEndian
        withUnsafeBytes(of: &value) { output.append(contentsOf: $0) }
    }
    appendLE(UInt16(0)) // Reserved.
    appendLE(UInt16(1)) // Icon, rather than a cursor.
    appendLE(UInt16(sizes.count))
    var offset = 6 + 16 * sizes.count
    for (size, png) in zip(sizes, pngs) {
        output.append(contentsOf: [UInt8(size % 256), UInt8(size % 256), 0, 0])
        appendLE(UInt16(1))
        appendLE(UInt16(32))
        appendLE(UInt32(png.count))
        appendLE(UInt32(offset))
        offset += png.count
    }
    for png in pngs { output.append(png) }
    try output.write(to: root.appendingPathComponent("assets/cinlum.ico"))
    print("assets/cinlum.ico")
}
try writeWindowsIcon()

try render("apps/apple/iOS/Assets.xcassets/AppIcon.appiconset/Cinlum.png", width: 1024, height: 1024, mode: "app")
try render("apps/apple/Shared/Brand.xcassets/CinlumMark.imageset/Mark.png", width: 512, height: 512, mode: "mark")
let tvRoot = "apps/apple/tvOS/Assets.xcassets/App Icon & Top Shelf Image.brandassets"
// Output dimensions come from the brand asset catalog, even on a clean run.
for (stack, width, height, scales) in [
    ("App Icon.imagestack", 400, 240, [1, 2]),
    ("App Icon - App Store.imagestack", 1280, 768, [1])
] {
    for layer in ["Front", "Back"] {
        let directory = "\(tvRoot)/\(stack)/\(layer).imagestacklayer/Content.imageset"
        for scale in scales {
            try render("\(directory)/\(layer)@\(scale)x.png", width: width * scale,
                       height: height * scale, mode: layer.lowercased())
        }
    }
}
for (shelf, width) in [("Top Shelf Image", 1920), ("Top Shelf Image Wide", 2320)] {
    for scale in [1, 2] {
        try render("\(tvRoot)/\(shelf).imageset/Shelf@\(scale)x.png",
                   width: width * scale, height: 720 * scale, mode: "app")
    }
}
