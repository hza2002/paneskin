// Developer-side display sampling. Build with swiftc -O -parse-as-library.
// Launch a dedicated Ghostty window and pass its PID, duration and a fresh
// readiness marker path. Output is one CSV row per complete compositor sample.
import AppKit
import CoreMedia
import CoreVideo
import ScreenCaptureKit

final class MotionSampler: NSObject, SCStreamOutput {
    let bounds: [Double]?
    private(set) var finished = false

    init(bounds: [Double]? = nil) { self.bounds = bounds }

    func stream(_ stream: SCStream, didOutputSampleBuffer buffer: CMSampleBuffer,
                of type: SCStreamOutputType) {
        guard !finished, type == .screen, buffer.isValid,
              let attachments = CMSampleBufferGetSampleAttachmentsArray(
                buffer, createIfNecessary: false) as? [[SCStreamFrameInfo: Any]],
              attachments.first?[.status] as? Int == SCFrameStatus.complete.rawValue,
              let pixels = CMSampleBufferGetImageBuffer(buffer),
              CVPixelBufferLockBaseAddress(pixels, .readOnly) == kCVReturnSuccess
        else { return }
        defer { CVPixelBufferUnlockBaseAddress(pixels, .readOnly) }
        guard let base = CVPixelBufferGetBaseAddress(pixels)?.assumingMemoryBound(to: UInt8.self)
        else { return }

        let width = CVPixelBufferGetWidth(pixels)
        let height = CVPixelBufferGetHeight(pixels)
        let rowBytes = CVPixelBufferGetBytesPerRow(pixels)
        var hash: UInt64 = 14695981039346656037
        var redPixels = 0
        let x0 = bounds.map { Int($0[0] * Double(width)) } ?? width / 4
        let y0 = bounds.map { Int($0[1] * Double(height)) } ?? height / 3
        let x1 = bounds.map { Int($0[2] * Double(width)) } ?? width * 3 / 4
        let y1 = bounds.map { Int($0[3] * Double(height)) } ?? height * 3 / 4
        for y in stride(from: y0, to: y1, by: 2) {
            for x in stride(from: x0, to: x1, by: 2) {
                let pixel = base + y * rowBytes + x * 4
                let red = Int(pixel[2])
                hash = (hash ^ UInt64(red)) &* 1099511628211
                if red > 65 && red > 2 * Int(pixel[1]) { redPixels += 1 }
            }
        }
        if bounds != nil {
            finished = true
            print(redPixels)
            return
        }
        let pts = CMTimeGetSeconds(CMSampleBufferGetPresentationTimeStamp(buffer))
        print("\(DispatchTime.now().uptimeNanoseconds),\(pts),\(hash),\(redPixels)")
    }
}

@main struct WindowMotion {
    static func main() async throws {
        let args = CommandLine.arguments
        guard args.count >= 4, let pid = Int32(args[1]), pid > 0 else { exit(2) }
        _ = NSApplication.shared
        _ = CGMainDisplayID()
        var windows: [SCWindow] = []
        for _ in 0..<25 {
            let content = try await SCShareableContent.excludingDesktopWindows(
                true, onScreenWindowsOnly: false)
            windows = content.windows.filter {
                $0.owningApplication?.processID == pid && $0.windowLayer == 0
            }
            if !windows.isEmpty { break }
            try await Task.sleep(nanoseconds: 200_000_000)
        }
        guard let window = windows.max(by: {
            $0.frame.width * $0.frame.height < $1.frame.width * $1.frame.height
        }) else { exit(3) }

        let config = SCStreamConfiguration()
        config.width = Int(window.frame.width)
        config.height = Int(window.frame.height)
        var bounds: [Double]?
        var seconds: UInt64 = 0
        if args[2] == "--snapshot" {
            guard args.count == 7, let left = Double(args[3]), let top = Double(args[4]),
                  let right = Double(args[5]), let bottom = Double(args[6]),
                  left >= 0, left < right, right <= 1,
                  top >= 0, top < bottom, bottom <= 1 else { exit(2) }
            bounds = [left, top, right, bottom]
        } else {
            guard args.count == 4, let duration = UInt64(args[2]), (1...120).contains(duration)
            else { exit(2) }
            seconds = duration
        }
        config.minimumFrameInterval = CMTime(value: 1, timescale: 120)
        config.pixelFormat = kCVPixelFormatType_32BGRA
        config.showsCursor = false
        config.queueDepth = 4
        let queue = DispatchQueue(label: "paneskin.window-motion")
        let sampler = MotionSampler(bounds: bounds)
        let stream = SCStream(filter: SCContentFilter(desktopIndependentWindow: window),
                              configuration: config, delegate: nil)
        try stream.addStreamOutput(sampler, type: .screen, sampleHandlerQueue: queue)
        try await stream.startCapture()
        if bounds != nil {
            for _ in 0..<200 {
                if queue.sync(execute: { sampler.finished }) { break }
                try await Task.sleep(nanoseconds: 20_000_000)
            }
            guard queue.sync(execute: { sampler.finished }) else { exit(4) }
        } else {
            try Data().write(to: URL(fileURLWithPath: args[3]), options: .withoutOverwriting)
            try await Task.sleep(nanoseconds: seconds * 1_000_000_000)
        }
        try await stream.stopCapture()
        queue.sync {}
    }
}
