#!/usr/bin/env swift
// Original Agent Screen artwork, drawn with AppKit/CoreGraphics; no external assets.
// swift MakeIcon.swift /path/to/AgentScreen.icns [--preview-dir /path/to/previews]
import AppKit
import Foundation

enum IconError: Error, CustomStringConvertible {
    case message(String)
    var description: String { if case let .message(text) = self { return text }; return "Icon generation failed" }
}

func color(_ hex: UInt32, _ alpha: CGFloat = 1) -> CGColor {
    CGColor(srgbRed: CGFloat((hex >> 16) & 255) / 255,
            green: CGFloat((hex >> 8) & 255) / 255,
            blue: CGFloat(hex & 255) / 255, alpha: alpha)
}

func gradient(_ context: CGContext, path: CGPath, colors: [CGColor], from: CGPoint, to: CGPoint) {
    context.saveGState()
    context.addPath(path)
    context.clip()
    let fill = CGGradient(colorsSpace: CGColorSpace(name: CGColorSpace.sRGB),
                          colors: colors as CFArray, locations: nil)!
    context.drawLinearGradient(fill, start: from, end: to,
                               options: [.drawsBeforeStartLocation, .drawsAfterEndLocation])
    context.restoreGState()
}

func renderIcon(pixels: Int) throws -> Data {
    guard let space = CGColorSpace(name: CGColorSpace.sRGB),
          let context = CGContext(data: nil, width: pixels, height: pixels, bitsPerComponent: 8,
                                  bytesPerRow: pixels * 4, space: space,
                                  bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue) else {
        throw IconError.message("Cannot create icon canvas")
    }
    let scale = CGFloat(pixels) / 1024
    func point(_ x: CGFloat, _ y: CGFloat) -> CGPoint { CGPoint(x: x * scale, y: y * scale) }
    func rounded(_ x: CGFloat, _ y: CGFloat, _ width: CGFloat, _ height: CGFloat, _ radius: CGFloat) -> CGPath {
        CGPath(roundedRect: CGRect(x: x * scale, y: y * scale, width: width * scale, height: height * scale),
               cornerWidth: radius * scale, cornerHeight: radius * scale, transform: nil)
    }
    context.setAllowsAntialiasing(true)
    context.setShouldAntialias(true)

    // The transparent perimeter and soft lower shadow sit comfortably alongside macOS app icons.
    let plate = rounded(64, 64, 896, 896, 202)
    context.saveGState()
    context.setShadow(offset: CGSize(width: 0, height: -14 * scale), blur: 27 * scale, color: color(0x000000, 0.34))
    context.setFillColor(color(0x10231C))
    context.addPath(plate)
    context.fillPath()
    context.restoreGState()
    gradient(context, path: plate, colors: [color(0x345B4E), color(0x19372C), color(0x091B15)],
             from: point(170, 1010), to: point(840, 20))

    context.saveGState()
    context.addPath(plate)
    context.clip()
    let light = CGGradient(colorsSpace: space,
                           colors: [color(0xC4FFE1, 0.16), color(0xC4FFE1, 0)] as CFArray,
                           locations: [0, 1])!
    context.drawRadialGradient(light, startCenter: point(252, 918), startRadius: 0,
                               endCenter: point(252, 918), endRadius: 830 * scale,
                               options: [.drawsAfterEndLocation])
    context.restoreGState()
    context.addPath(rounded(66, 66, 892, 892, 200))
    context.setStrokeColor(color(0xD5FFE9, 0.16))
    context.setLineWidth(max(0.5, 1.5 * scale))
    context.strokePath()

    if pixels <= 32 {
        // Optical-size variant: whole-pixel marks keep the face legible in Finder lists.
        let edge = CGFloat(pixels)
        let border = max(1, (edge / 16).rounded())
        let left = (edge * 0.25).rounded()
        let width = (edge * 0.5).rounded()
        context.setShouldAntialias(false)
        context.setFillColor(color(0xA9EBC8))
        context.fill(CGRect(x: left, y: left, width: width, height: width))
        context.setFillColor(color(0x112A20))
        context.fill(CGRect(x: left + border, y: left + border,
                            width: width - 2 * border, height: width - 2 * border))
        context.setFillColor(color(0xBCF5D8))
        let eye = border
        let first = (edge * 0.375).rounded()
        let second = (edge * 0.5625).rounded()
        context.fill(CGRect(x: first, y: second, width: eye, height: eye))
        context.fill(CGRect(x: second, y: second, width: eye, height: eye))
        context.fill(CGRect(x: first, y: first, width: (edge * 0.25).rounded(), height: eye))
    } else {
        // Same square display, two eyes, and horizontal mouth as the Android launcher mark.
        let bezel = rounded(268, 268, 488, 488, 53)
        context.saveGState()
        context.setShadow(offset: CGSize(width: 0, height: -12 * scale), blur: 24 * scale,
                          color: color(0x020D08, 0.52))
        context.setFillColor(color(0x82CBA7))
        context.addPath(bezel)
        context.fillPath()
        context.restoreGState()
        gradient(context, path: bezel, colors: [color(0xD3FFE9), color(0xA1E6C0), color(0x69B98E)],
                 from: point(330, 780), to: point(690, 244))
        context.addPath(rounded(270, 270, 484, 484, 51))
        context.setStrokeColor(color(0xF0FFF7, 0.38))
        context.setLineWidth(2 * scale)
        context.strokePath()

        let display = rounded(332, 332, 360, 360, 15)
        gradient(context, path: display, colors: [color(0x183D2B), color(0x0A1D14)],
                 from: point(400, 716), to: point(625, 300))
        context.addPath(display)
        context.setStrokeColor(color(0x06170E, 0.6))
        context.setLineWidth(3 * scale)
        context.strokePath()
        let marks = [rounded(406, 544, 74, 74, 9), rounded(544, 544, 74, 74, 9),
                     rounded(406, 406, 212, 74, 9)]
        for mark in marks {
            context.saveGState()
            context.setShadow(offset: .zero, blur: 11 * scale, color: color(0x7EF6B8, 0.24))
            context.addPath(mark)
            context.setFillColor(color(0xB7F4D3))
            context.fillPath()
            context.restoreGState()
            gradient(context, path: mark, colors: [color(0xD9FFEB), color(0x9AE6BA)],
                     from: point(440, 640), to: point(580, 380))
        }
    }
    guard let image = context.makeImage(),
          let png = NSBitmapImageRep(cgImage: image).representation(using: .png, properties: [:]) else {
        throw IconError.message("Cannot encode \(pixels)-pixel icon")
    }
    return png
}

do {
    let arguments = Array(CommandLine.arguments.dropFirst())
    guard arguments.count == 1 || (arguments.count == 3 && arguments[1] == "--preview-dir") else {
        throw IconError.message("Usage: swift MakeIcon.swift /path/to/AgentScreen.icns [--preview-dir /path/to/previews]")
    }
    let output = URL(fileURLWithPath: arguments[0]).standardizedFileURL
    guard output.pathExtension.lowercased() == "icns" else {
        throw IconError.message("Output must have an .icns extension")
    }
    let files = FileManager.default
    let temporary = files.temporaryDirectory.appendingPathComponent("agent-screen-icon-\(UUID().uuidString)")
    let iconset = temporary.appendingPathComponent("AgentScreen.iconset")
    try files.createDirectory(at: iconset, withIntermediateDirectories: true)
    defer { try? files.removeItem(at: temporary) }
    try files.createDirectory(at: output.deletingLastPathComponent(), withIntermediateDirectories: true)
    let preview = arguments.count == 3 ? URL(fileURLWithPath: arguments[2]).standardizedFileURL : nil
    if let preview { try files.createDirectory(at: preview, withIntermediateDirectories: true) }
    var rendered: [Int: Data] = [:]
    for points in [16, 32, 128, 256, 512] {
        for density in [1, 2] {
            let pixels = points * density
            if rendered[pixels] == nil { rendered[pixels] = try renderIcon(pixels: pixels) }
            let suffix = density == 2 ? "@2x" : ""
            let filename = "icon_\(points)x\(points)\(suffix).png"
            try rendered[pixels]!.write(to: iconset.appendingPathComponent(filename), options: .atomic)
            if let preview { try rendered[pixels]!.write(to: preview.appendingPathComponent(filename), options: .atomic) }
        }
    }
    let converter = Process()
    converter.executableURL = URL(fileURLWithPath: "/usr/bin/iconutil")
    converter.arguments = ["-c", "icns", "-o", output.path, iconset.path]
    try converter.run()
    converter.waitUntilExit()
    guard converter.terminationStatus == 0 else { throw IconError.message("iconutil failed") }
    print(output.path)
} catch {
    FileHandle.standardError.write(Data("\(error)\n".utf8))
    exit(1)
}
