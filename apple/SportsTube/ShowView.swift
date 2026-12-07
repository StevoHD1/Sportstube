import AppKit
import SwiftUI
import UniformTypeIdentifiers

/// The operator's screen: pads, the program picture, the rundown, and
/// tabs for the library, preflight and play log.
struct ShowView: View {
    @StateObject private var model = ShowModel()
    @State private var editing: PadDoc?
    @State private var showSettings = false

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            toolbar
            if let error = model.error {
                HStack {
                    Label(error, systemImage: "exclamationmark.triangle")
                        .foregroundStyle(.red)
                        .textSelection(.enabled)
                    Spacer()
                    Button("Dismiss") { model.error = nil }
                }
            }
            HStack(alignment: .top, spacing: 16) {
                VStack(alignment: .leading, spacing: 8) {
                    bankPicker
                    PadGrid(model: model, editing: $editing)
                    stopButtons
                }
                .frame(minWidth: 420)
                VStack(alignment: .leading, spacing: 8) {
                    program
                    RundownView(model: model)
                }
                .frame(minWidth: 380)
            }
            BottomTabs(model: model)
        }
        .sheet(item: $editing) { pad in
            PadEditor(pad: pad, isNew: model.show.pad(pad.slot) == nil) { edited in
                model.setPad(edited)
            }
        }
        .sheet(isPresented: $showSettings) {
            ShowSettings(model: model)
        }
    }

    // MARK: Toolbar

    private var title: String {
        let name = model.show.name.isEmpty ? "Untitled show" : model.show.name
        return name + ((model.status?.dirty ?? false) ? " — edited" : "")
    }

    private var toolbar: some View {
        HStack(spacing: 8) {
            VStack(alignment: .leading, spacing: 2) {
                Text(title).font(.title2.bold())
                Text("\(model.show.videoFormat)\(model.show.keyed ? " · fill + key" : "") · \(model.show.audioChannels) audio channels · window output")
                    .font(.caption)
                    .foregroundStyle(.secondary)
            }
            Spacer()
            Button("Undo") { model.undo() }
                .keyboardShortcut("z", modifiers: .command)
                .disabled(model.status?.undo == nil)
                .help(model.status?.undo.map { "Undo \($0)" } ?? "Nothing to undo")
            Button("Redo") { model.redo() }
                .keyboardShortcut("z", modifiers: [.command, .shift])
                .disabled(model.status?.redo == nil)
            Divider().frame(height: 20)
            Button("New") { model.newShow(format: model.show.videoFormat) }
            Button("Open…") { openShow() }
                .keyboardShortcut("o", modifiers: .command)
            Button("Save") { save(as: false) }
                .keyboardShortcut("s", modifiers: .command)
            Button("Save As…") { save(as: true) }
            Button("Settings…") { showSettings = true }
        }
    }

    private func openShow() {
        let panel = NSOpenPanel()
        panel.allowedContentTypes = [UTType(filenameExtension: "stvshow") ?? .json]
        guard panel.runModal() == .OK, let url = panel.url else { return }
        model.open(url)
    }

    private func save(as saveAs: Bool) {
        if !saveAs, model.status?.path != nil {
            model.save(to: nil)
            return
        }
        let panel = NSSavePanel()
        panel.allowedContentTypes = [UTType(filenameExtension: "stvshow") ?? .json]
        panel.nameFieldStringValue = (model.show.name.isEmpty ? "Show" : model.show.name) + ".stvshow"
        guard panel.runModal() == .OK, let url = panel.url else { return }
        model.save(to: url)
    }

    // MARK: Pads side

    private var bankPicker: some View {
        Picker("Bank", selection: $model.bank) {
            ForEach(Array(model.show.banks.enumerated()), id: \.offset) { i, name in
                Text(name).tag(i)
            }
        }
        .pickerStyle(.segmented)
        .labelsHidden()
    }

    private var stopButtons: some View {
        HStack {
            Button("Stop Overlay") { model.stopAll(layer: .overlay, seconds: 0) }
            Button("Fade All") { model.stopAll(layer: nil, seconds: 1) }
            Button("Stop All") { model.stopAll(layer: nil, seconds: 0) }
                .keyboardShortcut(.escape, modifiers: [])
                .tint(.red)
        }
    }

    // MARK: Program side

    private var program: some View {
        VStack(alignment: .leading, spacing: 6) {
            PreviewView(copy: { dst, len, w, h in model.preview(dst, len, w, h) })
                .aspectRatio(16.0 / 9.0, contentMode: .fit)
                .overlay(alignment: .topLeading) {
                    Text(model.status?.output.timecode ?? "")
                        .font(.system(.body, design: .monospaced))
                        .padding(4)
                        .background(.black.opacity(0.6))
                        .foregroundStyle(.white)
                        .padding(6)
                }
            HStack(spacing: 6) {
                ForEach(0..<2, id: \.self) { ch in
                    let peak = model.status?.output.peaks[ch] ?? 0
                    ProgressView(value: min(max(peak, 0), 1))
                        .tint(peak > 0.9 ? Color.red : Color.green)
                }
            }
            if let o = model.status?.output {
                let trouble = o.repeated > 0 || o.skipped > 0 || o.decodeErrors > 0
                Text("Late \(o.skipped) · repeated \(o.repeated) · decode errors \(o.decodeErrors)")
                    .font(.caption.monospacedDigit())
                    .foregroundStyle(trouble ? Color.orange : Color.secondary)
                if let e = o.lastError {
                    Text(e).font(.caption).foregroundStyle(.orange)
                }
            }
        }
    }
}

// MARK: - Pad grid

private struct PadGrid: View {
    @ObservedObject var model: ShowModel
    @Binding var editing: PadDoc?

    var body: some View {
        let show = model.show
        let columns = Array(repeating: GridItem(.flexible(), spacing: 6), count: max(show.columns, 1))
        let first = model.bank * show.slots
        LazyVGrid(columns: columns, spacing: 6) {
            ForEach(first..<(first + show.slots), id: \.self) { slot in
                PadButton(model: model, slot: slot, editing: $editing)
            }
        }
    }
}

private struct PadButton: View {
    @ObservedObject var model: ShowModel
    let slot: Int
    @Binding var editing: PadDoc?

    var body: some View {
        let pad = model.show.pad(slot)
        let state = model.status?.pads[slot]
        let playing = state?.state == "playing"
        let held = state?.state == "held"
        Button {
            if pad != nil {
                model.fire(slot)
            } else {
                chooseClip()
            }
        } label: {
            VStack(alignment: .leading, spacing: 3) {
                HStack {
                    Text("\(slot % max(model.show.slots, 1) + 1)")
                        .font(.caption2.monospacedDigit())
                        .foregroundStyle(.secondary)
                    Spacer()
                    if let pad = pad, pad.layer == .overlay {
                        Text("OVL").font(.caption2.bold()).foregroundStyle(.secondary)
                    }
                }
                Text(pad?.title ?? "+")
                    .font(pad == nil ? .title2 : .callout.bold())
                    .foregroundStyle(pad == nil ? Color.secondary : Color.primary)
                    .lineLimit(2)
                    .frame(maxWidth: .infinity, alignment: pad == nil ? .center : .leading)
                Spacer(minLength: 0)
                if let state = state, playing || held {
                    Text((held ? "HELD " : "") + Self.time(state.remaining))
                        .font(.caption.monospacedDigit().bold())
                } else if state?.state == "loaded" {
                    Text("ready").font(.caption2).foregroundStyle(.secondary)
                }
            }
            .padding(6)
            .frame(maxWidth: .infinity, minHeight: 64, alignment: .topLeading)
            .background(
                RoundedRectangle(cornerRadius: 6)
                    .fill(Self.color(pad?.color).opacity(pad == nil ? 0.05 : (playing ? 0.9 : 0.35)))
            )
            .overlay(
                RoundedRectangle(cornerRadius: 6)
                    .stroke(playing ? Color.green : (held ? Color.yellow : Color.clear), lineWidth: 3)
            )
        }
        .buttonStyle(.plain)
        .contextMenu {
            if let pad = pad {
                Button("Edit…") { editing = pad }
                Button("Stop") { model.stop(slot) }
                Button(held ? "Resume" : "Hold") { model.hold(slot) }
                Button("Add to Rundown") { model.addToRundown(slot) }
                Divider()
                Button("Clear Pad") { model.clearPad(slot) }
            } else {
                Button("Choose Clip…") { chooseClip() }
            }
        }
    }

    private func chooseClip() {
        let panel = NSOpenPanel()
        panel.allowedContentTypes = [.movie]
        guard panel.runModal() == .OK, let url = panel.url else { return }
        editing = PadDoc(slot: slot, file: url.path)
    }

    static func time(_ seconds: Double) -> String {
        let s = max(0, Int(seconds.rounded(.up)))
        return String(format: "%ld:%02ld", s / 60, s % 60)
    }

    static func color(_ hex: String?) -> Color {
        guard let hex = hex, hex.count == 7, hex.hasPrefix("#"),
              let v = UInt32(hex.dropFirst(), radix: 16)
        else { return Color.accentColor }
        return Color(
            red: Double((v >> 16) & 0xff) / 255,
            green: Double((v >> 8) & 0xff) / 255,
            blue: Double(v & 0xff) / 255
        )
    }
}

// MARK: - Rundown

private struct RundownView: View {
    @ObservedObject var model: ShowModel

    var body: some View {
        let items = model.show.rundown
        let standby = model.status?.standby
        VStack(alignment: .leading, spacing: 6) {
            HStack {
                Text("Rundown").font(.headline)
                Spacer()
                Button("GO") { model.go() }
                    .keyboardShortcut(.space, modifiers: [])
                    .controlSize(.large)
                    .disabled(standby == nil)
                    .help("Fires the standby line (Space)")
            }
            if items.isEmpty {
                Text("Right-click a pad and choose Add to Rundown.")
                    .font(.caption)
                    .foregroundStyle(.secondary)
            }
            ScrollView {
                VStack(spacing: 2) {
                    ForEach(Array(items.enumerated()), id: \.offset) { i, item in
                        row(i, item, standby: standby == i)
                    }
                }
            }
            .frame(minHeight: 80, maxHeight: 220)
        }
    }

    private func row(_ i: Int, _ item: RundownItemDoc, standby: Bool) -> some View {
        let title = model.show.pad(item.slot)?.title ?? "?"
        return HStack {
            Text("\(i + 1)").font(.caption.monospacedDigit()).frame(width: 22)
            VStack(alignment: .leading) {
                Text(title).bold()
                if !item.note.isEmpty {
                    Text(item.note).font(.caption).foregroundStyle(.secondary)
                }
            }
            Spacer()
            if standby {
                Text("STANDBY").font(.caption.bold()).foregroundStyle(.orange)
            } else {
                Button("Standby") { model.setStandby(i) }.controlSize(.small)
            }
            Button {
                move(i, by: -1)
            } label: { Image(systemName: "chevron.up") }
                .controlSize(.small)
                .disabled(i == 0)
            Button {
                move(i, by: 1)
            } label: { Image(systemName: "chevron.down") }
                .controlSize(.small)
                .disabled(i + 1 >= model.show.rundown.count)
            Button {
                var items = model.show.rundown
                items.remove(at: i)
                model.setRundown(items)
            } label: { Image(systemName: "xmark") }
                .controlSize(.small)
        }
        .padding(4)
        .background(standby ? Color.orange.opacity(0.15) : Color.clear)
    }

    private func move(_ i: Int, by step: Int) {
        var items = model.show.rundown
        let j = i + step
        guard items.indices.contains(i), items.indices.contains(j) else { return }
        items.swapAt(i, j)
        model.setRundown(items)
    }
}

// MARK: - Library, preflight, log

private struct BottomTabs: View {
    @ObservedObject var model: ShowModel
    @State private var tab = 0

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            Picker("", selection: $tab) {
                Text("Library").tag(0)
                Text("Preflight").tag(1)
                Text("Play Log").tag(2)
            }
            .pickerStyle(.segmented)
            .labelsHidden()
            .frame(maxWidth: 360)
            .onChange(of: tab) { _, _ in load() }
            .onAppear { load() }
            Group {
                switch tab {
                case 0: library
                case 1: preflight
                default: log
                }
            }
            .frame(minHeight: 120, maxHeight: 220)
        }
    }

    private func load() {
        switch tab {
        case 0: model.loadLibrary()
        case 1: model.runPreflight()
        default: model.loadLog()
        }
    }

    private var library: some View {
        VStack(alignment: .leading) {
            HStack {
                Button("Add Clips…") { addClips() }
                Button("Refresh") { model.loadLibrary() }
            }
            List(model.library) { item in
                HStack {
                    VStack(alignment: .leading) {
                        Text(item.name).bold()
                        Text(item.summary).font(.caption).foregroundStyle(.secondary)
                        ForEach(item.problems, id: \.self) { p in
                            Text(p).font(.caption).foregroundStyle(.orange)
                        }
                    }
                    Spacer()
                    if !item.pads.isEmpty {
                        Text("On pad " + item.pads.map { String($0 + 1) }.joined(separator: ", "))
                            .font(.caption)
                            .foregroundStyle(.secondary)
                    } else {
                        Button("Remove") { model.removeFile(item.file) }.controlSize(.small)
                    }
                }
            }
        }
    }

    private func addClips() {
        let panel = NSOpenPanel()
        panel.allowedContentTypes = [.movie]
        panel.allowsMultipleSelection = true
        guard panel.runModal() == .OK else { return }
        model.addFiles(panel.urls)
    }

    private var preflight: some View {
        VStack(alignment: .leading) {
            Button("Check Again") { model.runPreflight() }
            if model.problems.isEmpty {
                Label("Every pad's clip is there and fits the output format.", systemImage: "checkmark.circle")
                    .foregroundStyle(.green)
            }
            List(model.problems) { p in
                VStack(alignment: .leading) {
                    Text(p.slot.map { "Pad \($0 + 1): \(p.title)" } ?? "Show").bold()
                    Text(p.problem).font(.caption).foregroundStyle(.orange)
                }
            }
        }
    }

    private var log: some View {
        VStack(alignment: .leading) {
            HStack {
                Button("Refresh") { model.loadLog() }
                Button("Clear") { model.clearLog() }
                Button("Show Log Files") {
                    let folder = ShowModel.logFolder
                    try? FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
                    NSWorkspace.shared.open(folder)
                }
            }
            List(model.log) { line in
                HStack {
                    Text(line.started, style: .time).font(.caption.monospacedDigit())
                    Text(line.timecode).font(.caption.monospacedDigit())
                    Text(line.title).bold()
                    Spacer()
                    Text(line.open ? "playing" : String(format: "%.2f s", line.seconds))
                        .font(.caption.monospacedDigit())
                }
            }
        }
    }
}

// MARK: - Settings

private struct ShowSettings: View {
    @ObservedObject var model: ShowModel
    @Environment(\.dismiss) private var dismiss
    @State private var name = ""
    @State private var format = ""
    @State private var keyed = false
    @State private var channels = 2
    @State private var banks = ""
    @State private var slots = 16
    @State private var columns = 4
    @State private var formats: [String] = []

    var body: some View {
        Form {
            TextField("Show name", text: $name)
            Picker("Output format", selection: $format) {
                ForEach(formats, id: \.self) { Text($0).tag($0) }
            }
            Toggle("Fill + key", isOn: $keyed)
            Stepper("Audio channels: \(channels)", value: $channels, in: 2...16, step: 2)
            TextField("Banks (comma separated)", text: $banks)
            Stepper("Pads per bank: \(slots)", value: $slots, in: 1...64)
            Stepper("Columns: \(columns)", value: $columns, in: 1...12)
            Text("Changing the format, fill + key or channels stops everything.")
                .font(.caption)
                .foregroundStyle(.secondary)
            HStack {
                Spacer()
                Button("Cancel") { dismiss() }
                Button("OK") { apply() }.keyboardShortcut(.defaultAction)
            }
        }
        .padding(20)
        .frame(width: 420)
        .onAppear {
            formats = Core.formatNames()
            let show = model.show
            name = show.name
            format = show.videoFormat
            keyed = show.keyed
            channels = show.audioChannels
            banks = show.banks.joined(separator: ", ")
            slots = show.slots
            columns = show.columns
        }
    }

    private func apply() {
        let show = model.show
        if name != show.name {
            model.setName(name)
        }
        if format != show.videoFormat || keyed != show.keyed || channels != show.audioChannels {
            model.setOutput(format: format, keyed: keyed, channels: channels)
        }
        let names = banks.split(separator: ",")
            .map { $0.trimmingCharacters(in: .whitespaces) }
            .filter { !$0.isEmpty }
        if names != show.banks || slots != show.slots || columns != show.columns {
            model.setBanks(names.isEmpty ? ["Bank 1"] : names, slots: slots, columns: columns)
        }
        dismiss()
    }
}
