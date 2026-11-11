import AppKit
import Foundation
let args = CommandLine.arguments
if args.count < 2 { exit(2) }
guard let pid = Int32(args[1]) else { exit(2) }
if let app = NSRunningApplication(processIdentifier: pid) {
    let ok = app.activate(options: [.activateAllWindows, .activateIgnoringOtherApps])
    print(ok ? "activated" : "activation-failed")
} else {
    print("no-such-app")
    exit(3)
}
