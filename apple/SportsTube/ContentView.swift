import SwiftUI

struct ContentView: View {
    private let core = CoreInfo.load()

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 20) {
                header
                if core.abiOK {
                    PlaybackView()
                    MediaCheckView()
                }
            }
            .padding(24)
            .frame(maxWidth: 900)
            .frame(maxWidth: .infinity)
        }
    }

    private var header: some View {
        HStack(spacing: 16) {
            Image(systemName: "play.tv")
                .font(.system(size: 44))
                .foregroundStyle(.tint)
            VStack(alignment: .leading, spacing: 4) {
                Text("SportsTube")
                    .font(.largeTitle.bold())
                if core.abiOK {
                    Text("Core \(core.version) · " + (core.decklink ? "DeckLink output built in" : "DeckLink output not built in yet"))
                        .foregroundStyle(.secondary)
                } else {
                    Label("The app and its core don't match. Reinstall SportsTube.",
                          systemImage: "exclamationmark.triangle")
                        .foregroundStyle(.red)
                }
            }
        }
    }
}
