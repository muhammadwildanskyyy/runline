#!/usr/bin/env swift
import AppKit
import Foundation

enum BrandAssetError: Error, CustomStringConvertible {
    case usage
    case loadFailed(String)
    case renderFailed(String)
    case writeFailed(String)

    var description: String {
        switch self {
        case .usage:
            return "usage: render-brand-assets.swift app-icon <input> <output> <size> | menu-bar <input> <output> <height>"
        case .loadFailed(let path):
            return "failed to load image: \(path)"
        case .renderFailed(let step):
            return "failed to render \(step)"
        case .writeFailed(let path):
            return "failed to write \(path)"
        }
    }
}

func loadImage(_ path: String) throws -> NSImage {
    guard let image = NSImage(contentsOfFile: path) else {
        throw BrandAssetError.loadFailed(path)
    }
    return image
}

func makeBitmap(width: Int, height: Int) throws -> NSBitmapImageRep {
    guard let rep = NSBitmapImageRep(
        bitmapDataPlanes: nil,
        pixelsWide: width,
        pixelsHigh: height,
        bitsPerSample: 8,
        samplesPerPixel: 4,
        hasAlpha: true,
        isPlanar: false,
        colorSpaceName: .deviceRGB,
        bytesPerRow: 0,
        bitsPerPixel: 0
    ) else {
        throw BrandAssetError.renderFailed("bitmap \(width)x\(height)")
    }
    rep.size = NSSize(width: width, height: height)
    return rep
}

func writePNG(_ rep: NSBitmapImageRep, to path: String) throws {
    guard let data = rep.representation(using: .png, properties: [:]) else {
        throw BrandAssetError.renderFailed("PNG encoding")
    }
    do {
        try data.write(to: URL(fileURLWithPath: path))
    } catch {
        throw BrandAssetError.writeFailed(path)
    }
}

/// Renders a macOS-style rounded-square app icon from a square logo.
func renderAppIcon(input: String, output: String, size: Int) throws {
    let source = try loadImage(input)
    let rep = try makeBitmap(width: size, height: size)

    NSGraphicsContext.saveGraphicsState()
    NSGraphicsContext.current = NSGraphicsContext(bitmapImageRep: rep)

    let canvas = NSRect(x: 0, y: 0, width: size, height: size)
    NSColor.clear.setFill()
    canvas.fill()

    // Apple's macOS icon grid: 824x824 artwork centered in a 1024x1024 canvas,
    // with a ~185px corner radius.
    let inset = CGFloat(size) * (100.0 / 1024.0)
    let radius = CGFloat(size) * (185.0 / 1024.0)
    let artwork = NSRect(
        x: inset,
        y: inset,
        width: CGFloat(size) - (inset * 2),
        height: CGFloat(size) - (inset * 2)
    )

    let clip = NSBezierPath(roundedRect: artwork, xRadius: radius, yRadius: radius)
    clip.addClip()
    source.draw(
        in: artwork,
        from: NSRect(origin: .zero, size: source.size),
        operation: .sourceOver,
        fraction: 1.0
    )

    NSGraphicsContext.restoreGraphicsState()
    try writePNG(rep, to: output)
}

/// Returns the alpha bounding box of a bitmap. NSBitmapImageRep.colorAt uses a
/// top-left origin, which is also what CGImage.cropping expects.
func alphaBounds(of rep: NSBitmapImageRep, threshold: CGFloat = 0.01) -> NSRect? {
    let width = rep.pixelsWide
    let height = rep.pixelsHigh
    var minX = width
    var minY = height
    var maxX = -1
    var maxY = -1

    for y in 0..<height {
        for x in 0..<width {
            guard let color = rep.colorAt(x: x, y: y) else { continue }
            if color.alphaComponent > threshold {
                if x < minX { minX = x }
                if x > maxX { maxX = x }
                if y < minY { minY = y }
                if y > maxY { maxY = y }
            }
        }
    }

    guard maxX >= minX, maxY >= minY else { return nil }
    return NSRect(x: minX, y: minY, width: maxX - minX + 1, height: maxY - minY + 1)
}

/// Trims transparent padding and scales the mark to the requested pixel
/// height, preserving its aspect ratio for a menu-bar template image.
func renderMenuBarIcon(input: String, output: String, height: Int) throws {
    let source = try loadImage(input)
    guard let tiff = source.tiffRepresentation,
          let sourceRep = NSBitmapImageRep(data: tiff) else {
        throw BrandAssetError.renderFailed("source bitmap")
    }
    guard let bounds = alphaBounds(of: sourceRep),
          let cgImage = source.cgImage(forProposedRect: nil, context: nil, hints: nil),
          let cropped = cgImage.cropping(to: bounds) else {
        throw BrandAssetError.renderFailed("alpha crop")
    }

    let outputHeight = max(1, height)
    let outputWidth = max(1, Int((CGFloat(outputHeight) * bounds.width / bounds.height).rounded()))
    let outputSize = NSSize(width: outputWidth, height: outputHeight)
    let croppedImage = NSImage(cgImage: cropped, size: outputSize)
    let rep = try makeBitmap(width: outputWidth, height: outputHeight)

    NSGraphicsContext.saveGraphicsState()
    NSGraphicsContext.current = NSGraphicsContext(bitmapImageRep: rep)
    NSColor.clear.setFill()
    NSRect(origin: .zero, size: outputSize).fill()
    croppedImage.draw(
        in: NSRect(origin: .zero, size: outputSize),
        from: NSRect(origin: .zero, size: croppedImage.size),
        operation: .sourceOver,
        fraction: 1.0
    )
    NSGraphicsContext.restoreGraphicsState()

    try writePNG(rep, to: output)
}

do {
    let args = CommandLine.arguments
    guard args.count >= 5 else { throw BrandAssetError.usage }
    let mode = args[1]
    let input = args[2]
    let output = args[3]

    switch mode {
    case "app-icon":
        guard let size = Int(args[4]) else { throw BrandAssetError.usage }
        try renderAppIcon(input: input, output: output, size: size)
    case "menu-bar":
        guard let height = Int(args[4]) else { throw BrandAssetError.usage }
        try renderMenuBarIcon(input: input, output: output, height: height)
    default:
        throw BrandAssetError.usage
    }
} catch {
    FileHandle.standardError.write("render-brand-assets: \(error)\n".data(using: .utf8)!)
    exit(1)
}
