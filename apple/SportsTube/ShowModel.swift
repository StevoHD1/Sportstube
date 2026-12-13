import AppKit
import Foundation
import StvCoreC

// MARK: - The show document (mirrors stv-session's Show, snake_case JSON)

enum PadLayer: String, Codable, CaseIterable, Identifiable {
    case background, overlay
    var id: String { rawValue }
    var label: String { self == .background ? "Background" : "Overlay" }
}

enum PadAtEnd: String, Codable, CaseIterable, Identifiable {
    case stop, hold, loop
    var id: String { rawValue }
    var label: String {
        switch self {
        case .stop: return "Stop"
        case .hold: return "Hold last frame"
        case .loop: return "Loop"
        }
    }
}

struct PadDoc: Codable, Equatable {
    var slot: Int
    var title: String
    var file: String
    var color: String?
    var layer: PadLayer
    var atEnd: PadAtEnd
    var fadeIn: Double
    var fadeOut: Double
    /// The output's name ("" = the show's first output).
    var output: String

    init(slot: Int, file: String) {
        self.slot = slot
        self.file = file
        title = ((file as NSString).lastPathComponent as NSString).deletingPathExtension
        color = nil
        layer = .background
        atEnd = .stop
        fadeIn = 0
        fadeOut = 0
        output = ""
    }

    enum CodingKeys: String, CodingKey {
        case slot, title, file, color, layer, atEnd, fadeIn, fadeOut, output
    }

    init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        slot = try c.decode(Int.self, forKey: .slot)
        file = try c.decode(String.self, forKey: .file)
        title = try c.decodeIfPresent(String.self, forKey: .title) ?? ""
        color = try c.decodeIfPresent(String.self, forKey: .color)
        layer = try c.decodeIfPresent(PadLayer.self, forKey: .layer) ?? .background
        atEnd = try c.decodeIfPresent(PadAtEnd.self, forKey: .atEnd) ?? .stop
        fadeIn = try c.decodeIfPresent(Double.self, forKey: .fadeIn) ?? 0
        fadeOut = try c.decodeIfPresent(Double.self, forKey: .fadeOut) ?? 0
        output = try c.decodeIfPresent(String.self, forKey: .output) ?? ""
    }
}

/// A named output: channel `channel` (0-based) of node `node`.
struct OutputDoc: Codable, Equatable {
    var name: String
    var node: String
    var channel: Int
}

/// A node reached by address.
struct NodeDoc: Codable, Equatable {
    var name: String
    var address: String
}

/// The node inside the app.
let thisMac = "This Mac"

struct RundownItemDoc: Codable, Equatable {
    var slot: Int
    /// Pads fired together with `slot` on GO (other outputs or layers).
    var also: [Int]
    var note: String

    init(slot: Int, also: [Int] = [], note: String = "") {
        self.slot = slot
        self.also = also
        self.note = note
    }

    /// The line's pads: the main one first.
    var slots: [Int] { [slot] + also }

    enum CodingKeys: String, CodingKey {
        case slot, also, note
    }

    init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        slot = try c.decode(Int.self, forKey: .slot)
        also = try c.decodeIfPresent([Int].self, forKey: .also) ?? []
        note = try c.decodeIfPresent(String.self, forKey: .note) ?? ""
    }
}

struct ShowDoc: Decodable {
    var name: String
    var videoFormat: String
    var keyed: Bool
    var audioChannels: Int
    var banks: [String]
    var slots: Int
    var columns: Int
    var pads: [PadDoc]
    var rundown: [RundownItemDoc]
    var library: [String]
    var outputs: [OutputDoc]
    var nodes: [NodeDoc]
    var startDelay: Int

    static let empty = ShowDoc(
        name: "", videoFormat: "1080p59.94", keyed: false, audioChannels: 2,
        banks: ["Bank 1"], slots: 16, columns: 4, pads: [], rundown: [], library: [],
        outputs: [OutputDoc(name: "Program", node: thisMac, channel: 0)], nodes: [], startDelay: 6
    )

    func pad(_ slot: Int) -> PadDoc? {
        pads.first { $0.slot == slot }
    }

    /// The name of the output a pad plays on.
    func outputName(of pad: PadDoc) -> String {
        pad.output.isEmpty ? (outputs.first?.name ?? "") : pad.output
    }
}

// MARK: - Status

struct OutputStatusSummary {
    let timecode: String
    let rendered: Int
    let skipped: Int
    let repeated: Int
    let decoded: Int
    let decodeErrors: Int
    let lastError: String?
    let peaks: [Double]

    init(_ s: [String: Any]) {
        timecode = s["timecode"] as? String ?? ""
        rendered = s["rendered"] as? Int ?? 0
        skipped = s["skipped"] as? Int ?? 0
        repeated = s["repeated"] as? Int ?? 0
        decoded = s["decoded"] as? Int ?? 0
        decodeErrors = s["decode_errors"] as? Int ?? 0
        lastError = s["last_error"] as? String
        let p = s["peaks"] as? [Double] ?? []
        peaks = p.count >= 2 ? p : [0, 0]
    }
}

struct PadState {
    let state: String
    let remaining: Double
}

/// How the app's link to a node is doing.
struct LinkSummary {
    /// "local", "connecting", "online" or "offline".
    let state: String
    let address: String?
    let version: String?
    let rttMs: Double?
    let clockErrorMs: Double?
    let error: String?

    init(_ s: [String: Any]) {
        state = s["state"] as? String ?? "offline"
        address = s["address"] as? String
        version = s["version"] as? String
        rttMs = s["rtt_ms"] as? Double
        clockErrorMs = s["clock_error_ms"] as? Double
        error = s["error"] as? String
    }

    var isUp: Bool { state == "local" || state == "online" }
}

struct OutputSummary {
    let name: String
    let node: String
    let channel: Int
    let link: LinkSummary
    let status: OutputStatusSummary?
    let error: String?

    init(_ s: [String: Any]) {
        name = s["name"] as? String ?? ""
        node = s["node"] as? String ?? ""
        channel = s["channel"] as? Int ?? 0
        link = LinkSummary(s["link"] as? [String: Any] ?? [:])
        status = (s["status"] as? [String: Any]).map { OutputStatusSummary($0) }
        error = s["error"] as? String
    }
}

struct NodeSummary: Identifiable {
    let name: String
    let address: String?
    let discovered: Bool
    let added: Bool
    let outputs: [String]
    let link: LinkSummary?
    let version: String?
    var id: String { name }

    init(_ s: [String: Any]) {
        name = s["name"] as? String ?? ""
        address = s["address"] as? String
        discovered = s["discovered"] as? Bool ?? false
        added = s["added"] as? Bool ?? false
        outputs = s["outputs"] as? [String] ?? []
        link = (s["link"] as? [String: Any]).map { LinkSummary($0) }
        version = s["version"] as? String
    }
}

struct SessionStatusSummary {
    let dirty: Bool
    let path: String?
    let undo: String?
    let redo: String?
    let standby: Int?
    let outputs: [OutputSummary]
    let nodes: [NodeSummary]
    let pads: [Int: PadState]
    let logError: String?

    init?(_ json: Any?) {
        guard let s = json as? [String: Any] else { return nil }
        dirty = s["dirty"] as? Bool ?? false
        path = s["path"] as? String
        undo = s["undo"] as? String
        redo = s["redo"] as? String
        standby = s["standby"] as? Int
        outputs = (s["outputs"] as? [[String: Any]] ?? []).map { OutputSummary($0) }
        nodes = (s["nodes"] as? [[String: Any]] ?? []).map { NodeSummary($0) }
        var pads: [Int: PadState] = [:]
        for p in s["pads"] as? [[String: Any]] ?? [] {
            guard let slot = p["slot"] as? Int else { continue }
            pads[slot] = PadState(
                state: p["state"] as? String ?? "",
                remaining: p["remaining"] as? Double ?? 0
            )
        }
        self.pads = pads
        logError = s["log_error"] as? String
    }
}

struct LibraryItem: Identifiable {
    let file: String
    let name: String
    let summary: String
    let problems: [String]
    let pads: [Int]
    var id: String { file }
}

struct PreflightProblem: Identifiable {
    let id = UUID()
    let slot: Int?
    let title: String
    let node: String?
    let problem: String
}

struct LogLine: Identifiable {
    let id = UUID()
    let timecode: String
    let title: String
    let output: String
    let seconds: Double
    let open: Bool
    let started: Date
}

// MARK: - The session

/// Owns the core's session. Every call into it runs on one background
/// queue, in order, so the UI never waits for a clip to load; status and
/// the picture are read from the main thread without waiting.
final class ShowModel: ObservableObject {
    @Published private(set) var show = ShowDoc.empty
    @Published private(set) var status: SessionStatusSummary?
    @Published var error: String?
    @Published private(set) var library: [LibraryItem] = []
    @Published private(set) var problems: [PreflightProblem] = []
    @Published private(set) var log: [LogLine] = []
    @Published var bank = 0

    private(set) var session: OpaquePointer?
    private let work = DispatchQueue(label: "SportsTube.session", qos: .userInitiated)
    private var timer: Timer?

    init() {
        session = "1080p59.94".withCString { stv_session_new($0) }
        if session == nil {
            error = Core.lastError()
        }
        if let session = session {
            let dir = ShowModel.logFolder.path
            _ = dir.withCString { stv_session_set_log_dir(session, $0) }
        }
        reloadShow()
        timer = Timer.scheduledTimer(withTimeInterval: 0.1, repeats: true) { [weak self] _ in
            self?.refreshStatus()
        }
    }

    deinit {
        timer?.invalidate()
        if let session = session {
            work.async { stv_session_free(session) }
        }
    }

    /// Where the daily play logs are written.
    static var logFolder: URL {
        let base = FileManager.default.urls(for: .applicationSupportDirectory, in: .userDomainMask).first
            ?? URL(fileURLWithPath: NSTemporaryDirectory())
        return base.appendingPathComponent("SportsTube/Play Logs", isDirectory: true)
    }

    // MARK: Running calls

    /// Runs `call` on the session's queue; on failure shows the core's
    /// error. Then reloads the show and, if given, runs `then`.
    func run(_ call: @escaping (OpaquePointer) -> StvStatus, reload: Bool = true, then: (() -> Void)? = nil) {
        guard let session = session else { return }
        work.async { [weak self] in
            let result = call(session)
            let message = result == STV_STATUS_OK ? nil : Core.lastError()
            DispatchQueue.main.async {
                guard let self = self else { return }
                if let message = message {
                    self.error = message
                }
                if reload {
                    self.reloadShow()
                }
                then?()
            }
        }
    }

    /// Runs a call returning JSON on the session's queue.
    private func query(_ call: @escaping (OpaquePointer) -> UnsafeMutablePointer<CChar>?, done: @escaping (Any?) -> Void) {
        guard let session = session else { return }
        work.async {
            let json = Core.json(call(session))
            DispatchQueue.main.async { done(json) }
        }
    }

    func reloadShow() {
        query({ stv_session_show($0) }) { [weak self] json in
            guard let json = json,
                  let data = try? JSONSerialization.data(withJSONObject: json),
                  let show = try? ShowModel.decoder.decode(ShowDoc.self, from: data)
            else { return }
            self?.show = show
            if let self = self, self.bank >= show.banks.count {
                self.bank = 0
            }
        }
    }

    func refreshStatus() {
        guard let session = session else { return }
        // NULL while the session is busy loading: keep the last status.
        if let s = SessionStatusSummary(Core.json(stv_session_status(session))) {
            status = s
        }
    }

    func preview(output: Int, _ dst: UnsafeMutablePointer<UInt8>, _ len: Int, _ w: UInt32, _ h: UInt32) -> Bool {
        guard let session = session else { return false }
        return stv_session_preview(session, UInt32(output), dst, len, w, h)
    }

    static let decoder: JSONDecoder = {
        let d = JSONDecoder()
        d.keyDecodingStrategy = .convertFromSnakeCase
        return d
    }()

    static let encoder: JSONEncoder = {
        let e = JSONEncoder()
        e.keyEncodingStrategy = .convertToSnakeCase
        return e
    }()

    private static func json<T: Encodable>(_ value: T) -> String {
        guard let data = try? encoder.encode(value) else { return "null" }
        return String(data: data, encoding: .utf8) ?? "null"
    }

    // MARK: Show files

    func newShow(format: String) {
        run { s in format.withCString { stv_session_new_show(s, $0) } }
    }

    func open(_ url: URL) {
        run { s in url.path.withCString { stv_session_open(s, $0) } }
    }

    func save(to url: URL?) {
        run { s in
            if let url = url {
                return url.path.withCString { stv_session_save(s, $0) }
            }
            return stv_session_save(s, nil)
        }
    }

    // MARK: Edits

    func setPad(_ pad: PadDoc) {
        let json = ShowModel.json(pad)
        run { s in json.withCString { stv_session_set_pad(s, $0) } }
    }

    func clearPad(_ slot: Int) {
        run { s in stv_session_clear_pad(s, UInt32(slot)) }
    }

    func setRundown(_ items: [RundownItemDoc]) {
        let json = ShowModel.json(items)
        run { s in json.withCString { stv_session_set_rundown(s, $0) } }
    }

    func addToRundown(_ slot: Int) {
        var items = show.rundown
        items.append(RundownItemDoc(slot: slot))
        setRundown(items)
    }

    /// Adds a pad to the last rundown line, so GO fires it with the others.
    func addToLastRundownLine(_ slot: Int) {
        var items = show.rundown
        guard var last = items.popLast() else { return addToRundown(slot) }
        if last.slots.contains(slot) { return }
        last.also.append(slot)
        items.append(last)
        setRundown(items)
    }

    func setName(_ name: String) {
        run { s in name.withCString { stv_session_set_name(s, $0) } }
    }

    func setBanks(_ banks: [String], slots: Int, columns: Int) {
        let json = ShowModel.json(banks)
        run { s in json.withCString { stv_session_set_banks(s, $0, UInt32(slots), UInt32(columns)) } }
    }

    func setOutput(format: String, keyed: Bool, channels: Int) {
        run { s in format.withCString { stv_session_set_output_format(s, $0, keyed, UInt16(channels)) } }
    }

    func setOutputs(_ outputs: [OutputDoc], nodes: [NodeDoc], startDelay: Int) {
        let o = ShowModel.json(outputs)
        let n = ShowModel.json(nodes)
        run { s in
            o.withCString { op in
                n.withCString { np in stv_session_set_outputs(s, op, np, UInt32(startDelay)) }
            }
        }
    }

    func addFiles(_ urls: [URL]) {
        let json = ShowModel.json(urls.map { $0.path })
        run({ s in json.withCString { stv_session_add_files(s, $0) } }, then: { [weak self] in
            self?.loadLibrary()
        })
    }

    func removeFile(_ file: String) {
        run({ s in file.withCString { stv_session_remove_file(s, $0) } }, then: { [weak self] in
            self?.loadLibrary()
        })
    }

    func undo() {
        run { s in stv_session_undo(s) }
    }

    func redo() {
        run { s in stv_session_redo(s) }
    }

    // MARK: Playing

    func fire(_ slot: Int) {
        run({ s in stv_session_fire(s, UInt32(slot)) }, reload: false)
    }

    /// Fires pads together: the same frame on every output.
    func fireTogether(_ slots: [Int]) {
        let json = ShowModel.json(slots)
        run({ s in json.withCString { stv_session_fire_many(s, $0) } }, reload: false)
    }

    func stop(_ slot: Int) {
        run({ s in stv_session_stop(s, UInt32(slot)) }, reload: false)
    }

    func hold(_ slot: Int) {
        run({ s in stv_session_hold(s, UInt32(slot)) }, reload: false)
    }

    /// `layer`: nil for everything.
    func stopAll(layer: PadLayer?, seconds: Double) {
        let l: Int32 = layer == nil ? -1 : (layer == .background ? 0 : 1)
        run({ s in stv_session_stop_all(s, l, seconds) }, reload: false)
    }

    func setStandby(_ index: Int?) {
        let i = Int32(index ?? -1)
        run({ s in stv_session_set_standby(s, i) }, reload: false)
    }

    func go() {
        run({ s in stv_session_go(s) }, reload: false)
    }

    // MARK: Library, preflight, log

    func loadLibrary() {
        query({ stv_session_library($0) }) { [weak self] json in
            let list = json as? [[String: Any]] ?? []
            self?.library = list.map { e in
                let info = e["info"] as? [String: Any]
                var summary = "—"
                if let info = info {
                    let rate = (info["frame_rate"] as? [String: Any])?["name"] as? String ?? "?"
                    let w = info["width"] as? Int ?? 0
                    let h = info["height"] as? Int ?? 0
                    let frames = info["frames"] as? Int ?? 0
                    let alpha = info["alpha"] as? Bool ?? false
                    summary = "\(info["codec_name"] as? String ?? "?") · \(w)×\(h) · \(rate) · \(frames) frames" + (alpha ? " · alpha" : "")
                }
                return LibraryItem(
                    file: e["file"] as? String ?? "",
                    name: e["name"] as? String ?? "",
                    summary: summary,
                    problems: e["problems"] as? [String] ?? [],
                    pads: e["pads"] as? [Int] ?? []
                )
            }
        }
    }

    func runPreflight() {
        query({ stv_session_preflight($0) }) { [weak self] json in
            let list = json as? [[String: Any]] ?? []
            self?.problems = list.map {
                PreflightProblem(
                    slot: $0["slot"] as? Int,
                    title: $0["title"] as? String ?? "",
                    node: $0["node"] as? String,
                    problem: $0["problem"] as? String ?? ""
                )
            }
        }
    }

    func loadLog() {
        query({ stv_session_log($0) }) { [weak self] json in
            let list = json as? [[String: Any]] ?? []
            self?.log = list.reversed().map {
                LogLine(
                    timecode: $0["start_timecode"] as? String ?? "",
                    title: $0["title"] as? String ?? "",
                    output: $0["output"] as? String ?? "",
                    seconds: $0["seconds"] as? Double ?? 0,
                    open: $0["open"] as? Bool ?? false,
                    started: Date(timeIntervalSince1970: $0["started"] as? Double ?? 0)
                )
            }
        }
    }

    func clearLog() {
        run({ s in stv_session_clear_log(s) }, reload: false, then: { [weak self] in
            self?.loadLog()
        })
    }
}
