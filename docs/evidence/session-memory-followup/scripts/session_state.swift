import CoreGraphics
import Foundation
if let d = CGSessionCopyCurrentDictionary() as? [String: Any] {
    for k in ["CGSSessionScreenIsLocked", "CGSSessionOnConsoleKey", "kCGSSessionLoginDoneKey", "kCGSSessionUserNameKey"] {
        print(k, d[k] ?? "nil")
    }
} else { print("no session dictionary") }
