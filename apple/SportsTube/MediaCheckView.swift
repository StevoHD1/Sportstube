import AppKit
import SwiftUI
import UniformTypeIdentifiers

/// Pick a clip, see whether it fits an output format, and test how many
/// streams of it this Mac decodes in real time.
struct MediaCheckView: View {
    @State private var formats: [String] = []
    @State private var format = "1080p59.94"
    @State private var clip: ClipSummary?
    @State private var error: String?
    @State private var streams = 1
    @State private var keyed = false
    @State private var busy = false
    @State private var bench: BenchSummary?

    var body: some View {
        GroupBox("Media check") {
            VStack(alignment: .leading, spacing: 12) {
                HStack {
                    Picker("Output format", selection: $format) {
                        ForEach(formats, id: \.self) { Text($0).tag($0) }
                    }
                    .frame(maxWidth: 260)
                    .onChange(of: format) { _, _ in reprobe() }
                    Spacer()
                    Button("Choose Clip…") { chooseClip() }
                        .disabled(busy)
                }

                if let error = error {
                    Label(error, systemImage: "exclamationmark.triangle")
                        .foregroundStyle(.red)
                }

                if let clip = clip {
                    clipDetails(clip)
                    Divider()
                    HStack {
                        Stepper("Streams: \(streams)", value: $streams, in: 1...16)
                            .frame(maxWidth: 160)
                        Toggle("Fill + key (BGRA)", isOn: $keyed)
                        Spacer()
                        Button(busy ? "Testing…" : "Run Decode Test") { runBench(clip) }
                            .disabled(busy)
                    }
                    if busy {
                        ProgressView().controlSize(.small)
                    }
                    if let bench = bench {
                        Label(bench.text, systemImage: bench.realTime ? "checkmark.circle" : "xmark.circle")
                            .foregroundStyle(bench.realTime ? Color.green : Color.red)
                            .textSelection(.enabled)
                    }
                }
            }
            .padding(8)
        }
        .onAppear {
            if formats.isEmpty {
                formats = Core.formatNames()
            }
        }
    }

    @ViewBuilder
    private func clipDetails(_ clip: ClipSummary) -> some View {
        Grid(alignment: .leading, horizontalSpacing: 12, verticalSpacing: 4) {
            row("File", (clip.path as NSString).lastPathComponent)
            row("Codec", clip.codec)
            row("Size", clip.size)
            row("Rate", clip.rate + (clip.interlaced ? ", interlaced" : ""))
            row("Length", clip.duration)
            row("Alpha", clip.alpha ? "Yes (can key)" : "No")
            row("Audio", clip.audio)
        }
        if clip.problems.isEmpty {
            Label("Plays on \(format) as it is.", systemImage: "checkmark.circle")
                .foregroundStyle(.green)
        } else {
            ForEach(clip.problems, id: \.self) { problem in
                Label("For \(format): the clip \(problem).", systemImage: "exclamationmark.triangle")
                    .foregroundStyle(.orange)
            }
        }
    }

    private func row(_ name: String, _ value: String) -> some View {
        GridRow {
            Text(name).foregroundStyle(.secondary)
            Text(value).textSelection(.enabled)
        }
    }

    private func chooseClip() {
        let panel = NSOpenPanel()
        panel.allowedContentTypes = [.movie]
        panel.allowsMultipleSelection = false
        panel.canChooseDirectories = false
        guard panel.runModal() == .OK, let url = panel.url else { return }
        probe(url.path)
    }

    private func reprobe() {
        if let clip = clip {
            probe(clip.path)
        }
    }

    private func probe(_ path: String) {
        busy = true
        error = nil
        bench = nil
        let format = self.format
        DispatchQueue.global(qos: .userInitiated).async {
            let result = ClipSummary.probe(path: path, format: format)
            DispatchQueue.main.async {
                busy = false
                switch result {
                case .success(let summary):
                    clip = summary
                    keyed = summary.alpha
                case .failure(let e):
                    clip = nil
                    error = e.message
                }
            }
        }
    }

    private func runBench(_ clip: ClipSummary) {
        busy = true
        bench = nil
        error = nil
        let (path, streams, keyed) = (clip.path, self.streams, self.keyed)
        DispatchQueue.global(qos: .userInitiated).async {
            let result = BenchSummary.run(path: path, streams: streams, keyed: keyed)
            DispatchQueue.main.async {
                busy = false
                switch result {
                case .success(let summary): bench = summary
                case .failure(let e): error = e.message
                }
            }
        }
    }
}
