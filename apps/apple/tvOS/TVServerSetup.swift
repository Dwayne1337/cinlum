import SwiftUI

/// TV setup is a destination, not a compact sheet. Keep focus in the provider
/// rail until the viewer moves right to sign in.
struct TVServerSetup<Content: View>: View {
    @Environment(\.colorScheme) private var scheme
    @Binding var provider: Int
    @Environment(\.dismiss) private var dismiss
    @FocusState private var focused: Int?
    @Namespace private var scope
    @ViewBuilder let content: () -> Content

    private let names = ["Plex", "Jellyfin", "Emby"]
    private let symbols = ["chevron.right", "triangle", "diamond.fill"]
    private let colors: [Color] = [.orange, .cyan, .green]

    var body: some View {
        HStack(alignment: .center, spacing: 104) {
            VStack(alignment: .leading, spacing: 28) {
                HStack(spacing: 14) {
                    Image("CinlumMark").resizable().scaledToFit().frame(width: 56, height: 56)
                    Text("Cinlum").font(.system(size: 44, weight: .bold, design: .rounded))
                }
                Text("Connect a server").font(.system(size: 58, weight: .bold))
                Text("Choose where your media lives.")
                    .foregroundStyle(.secondary).font(.system(size: 30))
                VStack(spacing: 24) {
                    ForEach(names.indices, id: \.self) { index in
                        Button { provider = index } label: {
                            HStack(spacing: 24) {
                                Image(systemName: symbols[index]).font(.system(size: 32, weight: .heavy))
                                    .foregroundStyle(focused == index ? Color.black : colors[index]).frame(width: 48)
                                Text(names[index]).font(.system(size: 34, weight: .semibold))
                                Spacer()
                                if provider == index { Image(systemName: "checkmark.circle.fill") }
                            }
                            .padding(.horizontal, 28).frame(height: 94)
                            .foregroundStyle(focused == index ? Color.black : Color.primary)
                            .background(Color.primary.opacity(focused == index ? 0 : (provider == index ? 0.18 : 0.075)), in: RoundedRectangle(cornerRadius: 22))
                        }
                        .buttonStyle(.plain)
                        .focused($focused, equals: index)
                        .prefersDefaultFocus(index == provider, in: scope)
                    }
                }
                .padding(.vertical, 16)
                Button("Close") { dismiss() }.font(.system(size: 28))
            }
            .frame(width: 540, alignment: .leading)
            .focusSection()

            ScrollView {
                VStack(alignment: .leading, spacing: 32) {
                    Text(names[provider]).font(.system(size: 48, weight: .bold))
                    content()
                }
                .padding(56)
                .frame(maxWidth: .infinity, minHeight: 660, alignment: .leading)
            }
            .scrollBounceBehavior(.basedOnSize)
            .frame(maxWidth: 920, maxHeight: 820)
            .background(Color.primary.opacity(0.065), in: RoundedRectangle(cornerRadius: 42))
            .overlay(RoundedRectangle(cornerRadius: 42).stroke(Color.primary.opacity(0.12)))
            .focusSection()
        }
        .focusScope(scope)
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .background {
            LinearGradient(colors: scheme == .dark ? [Color(red: 0.10, green: 0.115, blue: 0.17), .black] : [Color(white: 0.94), .white], startPoint: .topLeading, endPoint: .bottomTrailing)
                .overlay(RadialGradient(colors: [colors[provider].opacity(0.15), .clear], center: .leading, startRadius: 0, endRadius: 900))
                .ignoresSafeArea()
        }
        .onExitCommand { dismiss() }
    }
}
