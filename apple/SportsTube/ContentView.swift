import SwiftUI

struct ContentView: View {
    private let core = CoreInfo.load()

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            header
                .padding(.horizontal, 24)
                .padding(.vertical, 12)
            if core.abiOK {
                TabView {
                    ShowView()
                        .tabItem { Text("Show") }
                    ScrollView {
                        MediaCheckView()
                            .padding(24)
                            .frame(maxWidth: 900)
                            .frame(maxWidth: .infinity)
                    }
                    .tabItem { Text("Media Check") }
                }
            } else {
                Spacer()
            }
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
