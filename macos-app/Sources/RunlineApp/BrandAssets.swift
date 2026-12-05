import AppKit

/// Loads brand artwork copied into `Runline.app/Contents/Resources`.
enum BrandAssets {
    /// Rounded-square app icon generated from `assets/logo.png`.
    static let appIcon: NSImage? = {
        let bundle = Bundle.main
        let url = bundle.url(forResource: "AppIcon", withExtension: "icns")
            ?? bundle.url(forResource: "AppIcon", withExtension: "png")
        guard let url else { return nil }
        return NSImage(contentsOf: url)
    }()

    /// Wide monochrome mark generated from `assets/icon.png`.
    /// Rendered as a template image so the menu bar adapts to light/dark mode.
    static var menuBarIcon: NSImage? {
        let bundle = Bundle.main
        let image = NSImage(named: "MenuBarIcon")
            ?? bundle.url(forResource: "MenuBarIcon", withExtension: "png")
                .flatMap(NSImage.init(contentsOf:))
        guard let image else { return nil }

        image.isTemplate = true
        if image.size.height > 0 {
            let height: CGFloat = 18
            image.size = NSSize(
                width: height * image.size.width / image.size.height,
                height: height
            )
        }
        return image
    }
}
