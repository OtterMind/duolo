// 生成应用图标：#0A0A0A 底、纯白的实心圆叠一个圆环、内侧一圈细亮边（深色壁纸上也看得出轮廓）。
// 比例都按图标方块算，和界面里的 Duolo 标志（DuoloMark）一样。
//   swift mobile/scripts/gen-app-icon.swift desktop crates/duolo-app/icons/icon.png   # 桌面：macOS 样式，四周留透明边
//   swift mobile/scripts/gen-app-icon.swift ios mobile/ios/Duolo/Assets.xcassets/AppIcon.appiconset/icon.png   # iOS：底铺满，不带透明
// 桌面的其他尺寸（32x32、128x128、icns、ico）用 `pnpm --dir app tauri icon icons/icon.png -o <临时目录>`（tauri 在 crates/duolo-app 里运行） 生成后拷回来，
// 官网的 server/site/icon.png（256）和 favicon.png（32）用 sips 从 icon.png 缩小。
import AppKit

let size: CGFloat = 1024
let desktop = CommandLine.arguments[1] == "desktop"
let space = CGColorSpace(name: CGColorSpace.sRGB)!
let alpha = desktop ? CGImageAlphaInfo.premultipliedLast : CGImageAlphaInfo.noneSkipLast
let ctx = CGContext(
    data: nil, width: Int(size), height: Int(size), bitsPerComponent: 8, bytesPerRow: 0, space: space, bitmapInfo: alpha.rawValue)!
func gray(_ v: CGFloat, _ a: CGFloat = 1) -> CGColor { CGColor(colorSpace: space, components: [v, v, v, a])! }

// 方块：桌面按 macOS 的图标模板（1024 里 824 见方、圆角 22.4%），iOS 铺满由系统切圆角。
let side: CGFloat = desktop ? 824 : size
let square = CGRect(x: (size - side) / 2, y: (size - side) / 2, width: side, height: side)
let radius = side * 0.224
let background = gray(10 / 255)
if desktop {
    ctx.addPath(CGPath(roundedRect: square, cornerWidth: radius, cornerHeight: radius, transform: nil))
    ctx.setFillColor(background)
    ctx.fillPath()
} else {
    ctx.setFillColor(background)
    ctx.fill(square)
}

// 内侧亮边：宽是方块的 2%，向内缩 1%。
let edge = side * 0.02
let inset = square.insetBy(dx: edge / 2, dy: edge / 2)
ctx.addPath(CGPath(roundedRect: inset, cornerWidth: radius - edge / 2, cornerHeight: radius - edge / 2, transform: nil))
ctx.setStrokeColor(gray(1, 0.22))
ctx.setLineWidth(edge)
ctx.strokePath()

// 标志：圆半径 23.92%，两个圆心各偏 7.59%，圆环内径 18.4%（都是方块边长的比例）。
let center = CGPoint(x: square.midX, y: square.midY)
let (r, hole, dx) = (side * 0.2392, side * 0.184, side * 0.0759)
func circle(_ x: CGFloat, _ r: CGFloat) -> CGRect { CGRect(x: x - r, y: center.y - r, width: 2 * r, height: 2 * r) }
ctx.setFillColor(gray(1))
ctx.fillEllipse(in: circle(center.x + dx, r))
ctx.setFillColor(background)
ctx.fillEllipse(in: circle(center.x + dx, hole))
ctx.setFillColor(gray(1))
ctx.fillEllipse(in: circle(center.x - dx, r))

let rep = NSBitmapImageRep(cgImage: ctx.makeImage()!)
try! rep.representation(using: .png, properties: [:])!.write(to: URL(filePath: CommandLine.arguments[2]))
