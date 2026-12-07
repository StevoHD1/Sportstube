import AppKit
import SwiftUI
import UniformTypeIdentifiers
import StvCoreC

/// A window output (no card needed) with two players, to try playback:
/// cut and fade in, hold, resume, fade out, stop, and a second layer.
struct PlaybackView: View {
    @StateObject private var model = PlaybackModel()
    @State private var formats: [String] = []
    @State private var format = "1080p59.94"
    @State private var keyed = false

    var body: some View {
        GroupBox("Playback test (window output)") {
            VStack(alignment: .leading, spacing: 12) {
                HStack {
                    Picker("Output format", selection: $format) {
                        ForEach(formats, id: \.self) { Text($0).tag($0) }
                    }
                    .frame(maxWidth: 260)
                    .disabled(model.isOpen)
                    Toggle("Fill + key", isOn: $keyed)
                        .disabled(model.isOpen)
                    Spacer()
                    if model.isOpen {
                        Button("Close Output") { model.close() }
                            .disabled(!model.loading.isEmpty)
                    } else {
                        Button("Open Output") { model.open(format: format, keyed: keyed) }
                    }
                }

                if let error = model.error {
                    Label(error, systemImage: "exclamationmark.triangle")
                        .foregroundStyle(.red)
                        .textSelection(.enabled)
                }

                if model.isOpen {
                    PreviewView(model: model)
                        .aspectRatio(16.0 / 9.0, contentMode: .fit)
                        .frame(maxWidth: .infinity)
                        .overlay(alignment: .topLeading) {
                            Text(model.status?.timecode ?? "")
                                .font(.system(.body, design: .monospaced))
                                .padding(4)
                                .background(.black.opacity(0.6))
                                .foregroundStyle(.white)
                                .padding(6)
                        }
                    meters
                    ForEach(0..<2, id: \.self) { player in
                        PlayerRow(model: model, player: player)
                    }
                    counters
                }
            }
            .padding(8)
        }
        .onAppear {
            if formats.isEmpty {
                formats = Core.formatNames()
            }
        }
        .onDisappear { model.close() }
    }

    private var meters: some View {
        HStack(spacing: 8) {
            Text("Audio")
                .foregroundStyle(.secondary)
            ForEach(0..<2, id: \.self) { ch in
                let peak = model.status?.peaks[ch] ?? 0
                ProgressView(value: Double(min(max(peak, 0), 1)))
                    .tint(peak > 0.9 ? Color.red : Color.green)
                Text(peak > 0 ? String(format: "%.0f dB", 20 * log10(Double(peak))) : "—")
                    .font(.caption.monospacedDigit())
                    .frame(width: 50, alignment: .trailing)
            }
        }
    }

    @ViewBuilder
    private var counters: some View {
        if let s = model.status {
            Text("Rendered \(s.rendered) · late (skipped) \(s.skipped) · repeated \(s.repeated) · decoded \(s.decoded) · decode errors \(s.decodeErrors)")
                .font(.caption.monospacedDigit())
                .foregroundStyle(s.repeated > 0 || s.skipped > 0 || s.decodeErrors > 0 ? Color.orange : Color.secondary)
            if let last = s.lastError {
                Text("Last decode error: \(last)")
                    .font(.caption)
                    .foregroundStyle(.orange)
            }
        }
    }
}

/// One player: its clip and transport buttons.
private struct PlayerRow: View {
    @ObservedObject var model: PlaybackModel
    let player: Int
    @State private var atEnd = "stop"

    var body: some View {
        let p = model.status?.players.first { $0.player == player }
        VStack(alignment: .leading, spacing: 6) {
            HStack {
                Text(player == 0 ? "Player 1 (bottom)" : "Player 2 (top)")
                    .font(.headline)
                Text(p?.clip ?? "No clip")
                    .foregroundStyle(.secondary)
                    .lineLimit(1)
                    .truncationMode(.middle)
                Spacer()
                Picker("At end", selection: $atEnd) {
                    Text("Stop").tag("stop")
                    Text("Hold last frame").tag("hold")
                    Text("Loop").tag("loop")
                }
                .frame(maxWidth: 200)
                Button(model.loading.contains(player) ? "Loading…" : "Load Clip…") {
                    chooseClip()
                }
                .disabled(model.loading.contains(player))
            }
            if let p = p, p.clip != nil {
                HStack {
                    Button("Play") { model.play(player, fadeSeconds: 0) }
                    Button("Fade In") { model.play(player, fadeSeconds: 0.5) }
                    Button("Hold") { model.hold(player) }
                    Button("Resume") { model.resume(player) }
                    Button("Fade Out") { model.fadeOut(player, seconds: 1) }
                    Button("Stop") { model.stop(player) }
                    Spacer()
                    Text("\(p.state) · \(p.position + 1) / \(p.length)")
                        .font(.body.monospacedDigit())
                        .foregroundStyle(p.state == "playing" ? Color.green : Color.secondary)
                }
            }
        }
        .padding(8)
        .background(RoundedRectangle(cornerRadius: 6).fill(Color.secondary.opacity(0.08)))
    }

    private func chooseClip() {
        let panel = NSOpenPanel()
        panel.allowedContentTypes = [.movie]
        panel.allowsMultipleSelection = false
        guard panel.runModal() == .OK, let url = panel.url else { return }
        model.load(player, path: url.path, atEnd: atEnd)
    }
}

/// Parsed `stv_output_status` JSON.
struct OutputStatusSummary {
    struct Player {
        let player: Int
        let clip: String?
        let state: String
        let position: Int
        let length: Int
    }

    let timecode: String
    let rendered: Int
    let skipped: Int
    let repeated: Int
    let decoded: Int
    let decodeErrors: Int
    let lastError: String?
    let peaks: [Float]
    let players: [Player]

    init?(_ json: Any?) {
        guard let s = json as? [String: Any] else { return nil }
        timecode = s["timecode"] as? String ?? ""
        rendered = s["rendered"] as? Int ?? 0
        skipped = s["skipped"] as? Int ?? 0
        repeated = s["repeated"] as? Int ?? 0
        decoded = s["decoded"] as? Int ?? 0
        decodeErrors = s["decode_errors"] as? Int ?? 0
        lastError = s["last_error"] as? String
        let p = (s["peaks"] as? [Double] ?? [0, 0]).map { Float($0) }
        peaks = p.count >= 2 ? p : [0, 0]
        players = (s["players"] as? [[String: Any]] ?? []).map {
            Player(
                player: $0["player"] as? Int ?? 0,
                clip: $0["clip"] as? String,
                state: $0["state"] as? String ?? "?",
                position: $0["position"] as? Int ?? 0,
                length: $0["length"] as? Int ?? 0
            )
        }
    }
}

/// Owns the core's output. The core is thread-safe; loading runs in the
/// background, everything else on the main thread.
final class PlaybackModel: ObservableObject {
    @Published private(set) var status: OutputStatusSummary?
    @Published var error: String?
    @Published private(set) var loading: Set<Int> = []
    @Published private(set) var isOpen = false

    /// The core's output; read by the preview.
    private(set) var output: OpaquePointer?
    private var timer: Timer?
    private var framesPerSecond = 60.0

    deinit {
        timer?.invalidate()
        // A load in the background still uses the output: leave it open.
        if let output = output, loading.isEmpty {
            stv_output_close(output)
        }
    }

    func open(format: String, keyed: Bool) {
        close()
        guard let out = format.withCString({ stv_output_open_window($0, keyed, 2) }) else {
            error = Core.lastError()
            return
        }
        output = out
        isOpen = true
        error = nil
        framesPerSecond = Core.frameRate(of: format) ?? 60
        timer = Timer.scheduledTimer(withTimeInterval: 0.1, repeats: true) { [weak self] _ in
            self?.refresh()
        }
    }

    func close() {
        // A load in the background still uses the output.
        guard loading.isEmpty else { return }
        timer?.invalidate()
        timer = nil
        if let output = output {
            stv_output_close(output)
        }
        output = nil
        isOpen = false
        status = nil
    }

    func refresh() {
        guard let output = output else { return }
        status = OutputStatusSummary(Core.json(stv_output_status(output)))
    }

    func load(_ player: Int, path: String, atEnd: String) {
        guard let output = output else { return }
        loading.insert(player)
        error = nil
        // `close` waits until no load is running, so `output` stays valid.
        DispatchQueue.global(qos: .userInitiated).async { [weak self] in
            let result = path.withCString { p in
                atEnd.withCString { e in Core.json(stv_output_load(output, UInt32(player), p, e)) }
            }
            let message = result == nil ? Core.lastError() : nil
            DispatchQueue.main.async {
                self?.loading.remove(player)
                if let message = message {
                    self?.error = "Couldn't load the clip: \(message)"
                }
                self?.refresh()
            }
        }
    }

    private func frames(_ seconds: Double) -> UInt32 {
        UInt32(max(0, (seconds * framesPerSecond).rounded()))
    }

    private func check(_ status: StvStatus) {
        error = status == STV_STATUS_OK ? nil : Core.lastError()
        refresh()
    }

    func play(_ player: Int, fadeSeconds: Double) {
        guard let output = output else { return }
        check(stv_output_play(output, UInt32(player), frames(fadeSeconds)))
    }

    func hold(_ player: Int) {
        guard let output = output else { return }
        check(stv_output_hold(output, UInt32(player)))
    }

    func resume(_ player: Int) {
        guard let output = output else { return }
        check(stv_output_resume(output, UInt32(player)))
    }

    func fadeOut(_ player: Int, seconds: Double) {
        guard let output = output else { return }
        check(stv_output_fade_out(output, UInt32(player), frames(seconds)))
    }

    func stop(_ player: Int) {
        guard let output = output else { return }
        check(stv_output_stop(output, UInt32(player)))
    }
}

/// Shows the output's picture, refreshed 30 times a second.
struct PreviewView: NSViewRepresentable {
    let model: PlaybackModel

    func makeNSView(context: Context) -> PreviewNSView {
        let view = PreviewNSView()
        view.model = model
        return view
    }

    func updateNSView(_ view: PreviewNSView, context: Context) {
        view.model = model
    }
}

final class PreviewNSView: NSView {
    weak var model: PlaybackModel?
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
        guard let output = model?.output else {
            layer?.contents = nil
            return
        }
        let w = width
        let h = height
        let shown = buffer.withUnsafeMutableBufferPointer { buf in
            stv_output_preview(output, buf.baseAddress, buf.count, UInt32(w), UInt32(h))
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
