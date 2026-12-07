import AppKit
import SwiftUI

/// Shows an output's picture, refreshed 30 times a second. `copy` fills a
/// BGRA buffer of the given size and returns whether there was a picture.
struct PreviewView: NSViewRepresentable {
    let copy: (UnsafeMutablePointer<UInt8>, Int, UInt32, UInt32) -> Bool

    func makeNSView(context: Context) -> PreviewNSView {
        let view = PreviewNSView()
        view.copy = copy
        return view
    }

    func updateNSView(_ view: PreviewNSView, context: Context) {
        view.copy = copy
    }
}

final class PreviewNSView: NSView {
    var copy: ((UnsafeMutablePointer<UInt8>, Int, UInt32, UInt32) -> Bool)?
    private var timer: Timer?
    private let width = 960
    private let height = 540
    private var buffer: [UInt8]

    override init(frame: NSRect) {
        buffer = [UInt8](repeating: 0, count: width * height * 4)
        super.init(frame: frame)
        wantsLayer = true
        layer?.backgroundColor = NSColor.black.cgColor
        layer?.contentsGravity = .resizeAspect
    }

    required init?(coder: NSCoder) {
        fatalError("not used")
    }

    override func viewDidMoveToWindow() {
        super.viewDidMoveToWindow()
        timer?.invalidate()
        timer = nil
        if window != nil {
            timer = Timer.scheduledTimer(withTimeInterval: 1.0 / 30.0, repeats: true) { [weak self] _ in
                self?.redraw()
            }
        }
    }

    private func redraw() {
        guard let copy = copy else { return }
        let w = width
        let h = height
        let shown = buffer.withUnsafeMutableBufferPointer { buf -> Bool in
            guard let base = buf.baseAddress else { return false }
            return copy(base, buf.count, UInt32(w), UInt32(h))
        }
        guard shown, let provider = CGDataProvider(data: Data(buffer) as CFData) else { return }
        let info = CGBitmapInfo(rawValue: CGImageAlphaInfo.noneSkipFirst.rawValue | CGBitmapInfo.byteOrder32Little.rawValue)
        layer?.contents = CGImage(
            width: w, height: h, bitsPerComponent: 8, bitsPerPixel: 32, bytesPerRow: w * 4,
            space: CGColorSpaceCreateDeviceRGB(), bitmapInfo: info, provider: provider,
            decode: nil, shouldInterpolate: true, intent: .defaultIntent
        )
    }
}
