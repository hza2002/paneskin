import CoreGraphics
import Foundation
let opts = CGWindowListOption(arrayLiteral: .optionAll, .excludeDesktopElements)
if let info = CGWindowListCopyWindowInfo(opts, kCGNullWindowID) as? [[String: Any]] {
    for w in info {
        let owner = w[kCGWindowOwnerName as String] as? String ?? ""
        let pid = w[kCGWindowOwnerPID as String] as? Int ?? 0
        let name = w[kCGWindowName as String] as? String ?? ""
        let num = w[kCGWindowNumber as String] as? Int ?? 0
        let layer = w[kCGWindowLayer as String] as? Int ?? 0
        let onscreen = w[kCGWindowIsOnscreen as String] as? Bool ?? false
        let bounds = w[kCGWindowBounds as String] as? [String: Any] ?? [:]
        print("\(num)\t\(pid)\t\(layer)\t\(onscreen)\t\(owner)\t\(name)\t\(bounds)")
    }
}
