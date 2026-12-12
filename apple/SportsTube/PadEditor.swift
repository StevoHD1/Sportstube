import AppKit
import SwiftUI
import UniformTypeIdentifiers

extension PadDoc: Identifiable {
    var id: Int { slot }
}

/// Edits one pad: clip, title, layer, what happens at the end, fades and
/// colour.
struct PadEditor: View {
    @State var pad: PadDoc
    let isNew: Bool
    /// The show's output names.
    let outputs: [String]
    let save: (PadDoc) -> Void
    @Environment(\.dismiss) private var dismiss

    private struct Swatch: Identifiable {
        let name: String
        let hex: String?
        var id: String { name }
    }

    private static let colors: [Swatch] = [
        Swatch(name: "Default", hex: nil), Swatch(name: "Red", hex: "#D64545"),
        Swatch(name: "Orange", hex: "#E08A2E"), Swatch(name: "Yellow", hex: "#D9C23A"),
        Swatch(name: "Green", hex: "#3FA45B"), Swatch(name: "Teal", hex: "#2E9C9C"),
        Swatch(name: "Blue", hex: "#3D74D6"), Swatch(name: "Purple", hex: "#8A55C9"),
    ]

    init(pad: PadDoc, isNew: Bool, outputs: [String], save: @escaping (PadDoc) -> Void) {
        var pad = pad
        if !outputs.contains(pad.output) {
            pad.output = outputs.first ?? ""
        }
        _pad = State(initialValue: pad)
        self.isNew = isNew
        self.outputs = outputs
        self.save = save
    }

    var body: some View {
        Form {
            TextField("Title", text: $pad.title)
            HStack {
                Text((pad.file as NSString).lastPathComponent)
                    .lineLimit(1)
                    .truncationMode(.middle)
                    .help(pad.file)
                Spacer()
                Button("Choose Clip…") { chooseClip() }
            }
            if outputs.count > 1 {
                Picker("Output", selection: $pad.output) {
                    ForEach(outputs, id: \.self) { name in
                        Text(name).tag(name)
                    }
                }
            }
            Picker("Layer", selection: $pad.layer) {
                ForEach(PadLayer.allCases) { Text($0.label).tag($0) }
            }
            Picker("At the end", selection: $pad.atEnd) {
                ForEach(PadAtEnd.allCases) { Text($0.label).tag($0) }
            }
            Stepper(String(format: "Fade in: %.1f s", pad.fadeIn), value: $pad.fadeIn, in: 0...10, step: 0.1)
            Stepper(String(format: "Fade out: %.1f s", pad.fadeOut), value: $pad.fadeOut, in: 0...10, step: 0.1)
            Picker("Colour", selection: $pad.color) {
                ForEach(Self.colors) { swatch in
                    Text(swatch.name).tag(swatch.hex)
                }
            }
            Text("A pad replaces whatever is playing on its layer, on the same frame. Overlay pads play over the background.")
                .font(.caption)
                .foregroundStyle(.secondary)
            HStack {
                Spacer()
                Button("Cancel") { dismiss() }
                Button(isNew ? "Add Pad" : "Save") {
                    save(pad)
                    dismiss()
                }
                .keyboardShortcut(.defaultAction)
                .disabled(pad.file.isEmpty)
            }
        }
        .padding(20)
        .frame(width: 440)
    }

    private func chooseClip() {
        let panel = NSOpenPanel()
        panel.allowedContentTypes = [.movie]
        guard panel.runModal() == .OK, let url = panel.url else { return }
        let oldTitle = ((pad.file as NSString).lastPathComponent as NSString).deletingPathExtension
        if pad.title.isEmpty || pad.title == oldTitle {
            pad.title = (url.lastPathComponent as NSString).deletingPathExtension
        }
        pad.file = url.path
    }
}
