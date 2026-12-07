import Foundation
import StvCoreC

/// Small helpers over the Rust core's C API.
enum Core {
    /// The calling thread's last error from the core.
    static func lastError() -> String {
        var buf = [CChar](repeating: 0, count: 512)
        _ = stv_last_error_message(&buf, buf.count)
        let message = String(cString: buf)
        return message.isEmpty ? "Unknown error" : message
    }

    /// Parses (and frees) a JSON string returned by the core.
    static func json(_ ptr: UnsafeMutablePointer<CChar>?) -> Any? {
        guard let ptr = ptr else { return nil }
        defer { stv_string_free(ptr) }
        let data = Data(bytes: ptr, count: strlen(ptr))
        return try? JSONSerialization.jsonObject(with: data)
    }

    /// Frames per second of an output format, e.g. 59.94.
    static func frameRate(of format: String) -> Double? {
        guard let list = json(stv_formats()) as? [[String: Any]],
              let entry = list.first(where: { $0["name"] as? String == format }),
              let rate = entry["rate"] as? String
        else { return nil }
        if let value = Double(rate) { return value }
        let parts = rate.split(separator: "/").compactMap { Double($0) }
        return parts.count == 2 && parts[1] != 0 ? parts[0] / parts[1] : nil
    }

    /// Output format names, e.g. "1080p59.94".
    static func formatNames() -> [String] {
        guard let list = json(stv_formats()) as? [[String: Any]] else { return [] }
        return list.compactMap { $0["name"] as? String }
    }
}

/// A probed clip, ready to show.
struct ClipSummary {
    let path: String
    let codec: String
    let size: String
    let rate: String
    let duration: String
    let alpha: Bool
    let interlaced: Bool
    let audio: String
    let problems: [String]

    /// Probes a clip (slow: call off the main thread).
    static func probe(path: String, format: String) -> Result<ClipSummary, CoreError> {
        let result = path.withCString { p in
            format.withCString { f in Core.json(stv_media_probe(p, f)) }
        }
        guard let info = result as? [String: Any] else {
            return .failure(CoreError(message: Core.lastError()))
        }
        let width = info["width"] as? Int ?? 0
        let height = info["height"] as? Int ?? 0
        let rate = (info["frame_rate"] as? [String: Any])?["name"] as? String ?? "?"
        let frames = info["frames"] as? Int ?? 0
        let seconds = info["seconds"] as? Double ?? 0
        let channels = info["audio_channels"] as? Int ?? 0
        let sampleRate = info["audio_sample_rate"] as? Int ?? 0
        return .success(ClipSummary(
            path: path,
            codec: info["codec_name"] as? String ?? "?",
            size: "\(width) × \(height)",
            rate: "\(rate) fps",
            duration: String(format: "%.2f s (%ld frames)", seconds, frames),
            alpha: info["alpha"] as? Bool ?? false,
            interlaced: info["interlaced"] as? Bool ?? false,
            audio: channels == 0 ? "None" : "\(channels) channels, \(sampleRate) Hz",
            problems: info["problems"] as? [String] ?? []
        ))
    }
}

struct CoreError: Error {
    let message: String
}

/// Result of a decode test.
struct BenchSummary {
    let text: String
    let realTime: Bool

    /// Runs the decode test (slow: seconds; call off the main thread).
    static func run(path: String, streams: Int, keyed: Bool) -> Result<BenchSummary, CoreError> {
        let frames: UInt32 = 300
        let result = path.withCString { p in
            Core.json(stv_media_benchmark(p, UInt32(streams), frames, keyed))
        }
        guard let r = result as? [String: Any] else {
            return .failure(CoreError(message: Core.lastError()))
        }
        let total = r["total_fps"] as? Double ?? 0
        let slowest = r["slowest_stream_fps"] as? Double ?? 0
        let estimate = r["estimated_real_time_streams"] as? Double ?? 0
        let realTime = r["real_time"] as? Bool ?? false
        let n = r["streams"] as? Int ?? streams
        let verdict = realTime ? "keeps up in real time" : "does NOT keep up in real time"
        let text = String(
            format: "%ld stream%@ as %@: %.0f fps in total, slowest stream %.0f fps — %@.\nThis Mac could decode about %.1f streams of this clip at once.",
            n, n == 1 ? "" : "s", keyed ? "fill + key (BGRA)" : "10-bit 4:2:2",
            total, slowest, verdict, estimate
        )
        return .success(BenchSummary(text: text, realTime: realTime))
    }
}
