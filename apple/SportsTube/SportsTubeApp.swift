import SwiftUI
import StvCoreC

@main
struct SportsTubeApp: App {
    var body: some Scene {
        WindowGroup("SportsTube") {
            ContentView()
                .frame(minWidth: 1100, minHeight: 760)
        }
    }
}

/// What the Rust core reports about itself.
struct CoreInfo {
    let version: String
    let decklink: Bool
    let abiOK: Bool

    static func load() -> CoreInfo {
        let abiOK = stv_abi_check(MemoryLayout<StvBuildInfo>.size)
        var info = StvBuildInfo()
        guard abiOK, stv_build_info(&info) == STV_STATUS_OK else {
            return CoreInfo(version: "?", decklink: false, abiOK: abiOK)
        }
        let version = withUnsafeBytes(of: info.version) { raw in
            String(decoding: raw.prefix(while: { $0 != 0 }), as: UTF8.self)
        }
        return CoreInfo(version: version, decklink: info.decklink, abiOK: true)
    }
}
