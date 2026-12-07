import SwiftUI

struct ContentView: View {
    private let core = CoreInfo.load()

    var body: some View {
        VStack(spacing: 16) {
            Image(systemName: "play.tv")
                .font(.system(size: 56))
                .foregroundStyle(.tint)
            Text("SportsTube")
                .font(.largeTitle.bold())
            if core.abiOK {
                Text("Core \(core.version)")
                    .foregroundStyle(.secondary)
                Label(
                    core.decklink ? "DeckLink output built in" : "DeckLink output not built in yet",
                    systemImage: core.decklink ? "checkmark.circle" : "xmark.circle"
                )
                .foregroundStyle(.secondary)
            } else {
                Label("The app and its core don't match. Reinstall SportsTube.",
                      systemImage: "exclamationmark.triangle")
                    .foregroundStyle(.red)
            }
        }
        .padding(40)
        .frame(maxWidth: .infinity, maxHeight: .infinity)
    }
}
