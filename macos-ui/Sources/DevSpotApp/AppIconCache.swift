import AppKit

/// Caches native macOS app and document icons fetched via `NSWorkspace`.
@MainActor
final class AppIconCache {
    static let shared = AppIconCache()

    private let cache: NSCache<NSString, NSImage> = {
        let cache = NSCache<NSString, NSImage>()
        cache.countLimit = 256
        return cache
    }()

    private init() {}

    /// Returns a 22×22pt native macOS icon for an existing file or bundle path.
    func icon(forFile path: String) -> NSImage? {
        guard !path.isEmpty else {
            return nil
        }

        let key = path as NSString
        if let cached = cache.object(forKey: key) {
            return cached
        }

        guard FileManager.default.fileExists(atPath: path) else {
            return nil
        }

        let icon = NSWorkspace.shared.icon(forFile: path)
        icon.size = NSSize(width: 22, height: 22)
        cache.setObject(icon, forKey: key)
        return icon
    }
}
