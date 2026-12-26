import AppKit
func draw(_ path: String, _ pt: Int, _ scale: Int) -> [UInt8] {
    let img = NSImage(contentsOfFile: path)!; img.size = NSSize(width: pt, height: pt)
    let px = pt * scale
    let r = NSBitmapImageRep(bitmapDataPlanes: nil, pixelsWide: px, pixelsHigh: px, bitsPerSample: 8, samplesPerPixel: 4, hasAlpha: true, isPlanar: false, colorSpaceName: .deviceRGB, bytesPerRow: px * 4, bitsPerPixel: 32)!
    r.size = NSSize(width: pt, height: pt)
    NSGraphicsContext.saveGraphicsState(); NSGraphicsContext.current = NSGraphicsContext(bitmapImageRep: r)
    img.draw(in: NSRect(x: 0, y: 0, width: pt, height: pt)); NSGraphicsContext.restoreGraphicsState()
    return Array(UnsafeBufferPointer(start: r.bitmapData!, count: px * px * 4))
}
let a = CommandLine.arguments
for pt in [16, 20, 32, 40, 48, 64, 96, 128, 200, 256, 512] { for s in [1, 2] {
    let x = draw(a[1], pt, s), y = draw(a[2], pt, s)
    let worst = zip(x, y).map { abs(Int($0) - Int($1)) }.max()!
    print("\(pt)pt @\(s)x: largest difference \(worst) of 255")
} }
