import SwiftUI

/// Unified search bar component used across Search, Explore, and Online Subtitles.
struct CinlumSearchBar: View {
    let placeholder: String
    @Binding var text: String
    var onSubmit: () -> Void
    var onClear: (() -> Void)? = nil

    @EnvironmentObject private var appState: AppState
    @FocusState private var isFocused: Bool

    private var accentColor: Color {
        CinlumTheme.accent(from: appState.settings.accentHex)
    }

    private var searchPrompt: Text? {
        #if os(tvOS)
        Text(placeholder).foregroundColor(isFocused ? .black.opacity(0.82) : .white.opacity(0.82))
        #else
        nil
        #endif
    }

    var body: some View {
        HStack(spacing: 10) {
            Image(systemName: "magnifyingglass")
                .font(.system(size: CinlumLayout.tv(14, 30), weight: .semibold))
                .foregroundStyle(isFocused ? accentColor : .secondary)

            TextField(placeholder, text: $text, prompt: searchPrompt)
                .textFieldStyle(.plain)
                .font(.system(size: CinlumLayout.tv(14, 30)))
                .focused($isFocused)
                #if os(iOS)
                .submitLabel(.search)
                .autocorrectionDisabled()
                .frame(minHeight: 24)
                #endif
                .onSubmit(onSubmit)

            if !text.isEmpty {
                Button {
                    text = ""
                    onClear?()
                } label: {
                    Image(systemName: "xmark.circle.fill")
                        .font(.system(size: CinlumLayout.tv(14, 30)))
                        .foregroundStyle(.secondary)
                }
                .buttonStyle(.plain)
            }
        }
        .padding(.horizontal, 14)
        .padding(.vertical, CinlumLayout.tv(10, 20))
        .background(CinlumTheme.surface(for: appState.settings.themeMode), in: RoundedRectangle(cornerRadius: 12))
        .overlay(
            RoundedRectangle(cornerRadius: 12)
                .strokeBorder(isFocused ? accentColor.opacity(0.8) : .white.opacity(0.08), lineWidth: isFocused ? 1.5 : 1)
        )
    }
}
