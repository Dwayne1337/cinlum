import SwiftUI
import CoreImage.CIFilterBuiltins

enum CinlumTheme {
    static func accent(from hex: String) -> Color {
        let color = Color(hex: hex) ?? Color(red: 0.90, green: 0.63, blue: 0.05)
        #if os(iOS)
        // Preserve the selected hue, but keep links legible on grouped surfaces too.
        let rgba = color.resolve(in: EnvironmentValues())
        let lightness = 0.2126 * rgba.linearRed + 0.7152 * rgba.linearGreen + 0.0722 * rgba.linearBlue
        return Color(uiColor: UIColor { traits in
            let dark = traits.userInterfaceStyle == .dark
            let target = dark ? max(lightness, 0.26) : min(lightness, 0.135)
            func channel(_ value: Float) -> Double {
                if target == lightness { return Double(value) }
                if dark { return Double(value + (1 - value) * (target - lightness) / (1 - lightness)) }
                return Double(value * target / lightness)
            }
            return UIColor(Color(.sRGBLinear, red: channel(rgba.linearRed), green: channel(rgba.linearGreen), blue: channel(rgba.linearBlue)))
        })
        #else
        return color
        #endif
    }

    static func background(for mode: ThemeMode) -> Color {
        switch mode {
        case .oled:
            return Color.black
        case .light:
            #if os(macOS)
            return Color(nsColor: .windowBackgroundColor)
            #elseif os(iOS)
            return Color(uiColor: .systemBackground)
            #else
            return Color(white: 0.96)
            #endif
        case .system:
            #if os(iOS)
            return Color(uiColor: .systemBackground)
            #elseif os(macOS)
            return Color(nsColor: .windowBackgroundColor)
            #else
            return Color(uiColor: UIColor { traits in
                UIColor(background(for: traits.userInterfaceStyle == .dark ? .dark : .light))
            })
            #endif
        case .dark:
            return Color.black
        }
    }

    static func surface(for mode: ThemeMode) -> Color {
        switch mode {
        case .oled:
            return Color(white: 0.07)
        case .light:
            #if os(macOS)
            return Color(nsColor: .controlBackgroundColor)
            #elseif os(iOS)
            return Color(uiColor: .secondarySystemBackground)
            #else
            return Color.white
            #endif
        case .system:
            #if os(iOS)
            return Color(uiColor: .secondarySystemBackground)
            #elseif os(macOS)
            return Color(nsColor: .windowBackgroundColor)
            #else
            return Color(uiColor: UIColor { traits in
                UIColor(surface(for: traits.userInterfaceStyle == .dark ? .dark : .light))
            })
            #endif
        case .dark:
            return Color(white: 17.0 / 255.0)
        }
    }

    static func colorScheme(for mode: ThemeMode) -> ColorScheme? {
        switch mode {
        case .system: return nil
        case .light: return .light
        case .dark, .oled: return .dark
        }
    }
}

extension Color {
    init?(hex: String) {
        let cleaned = hex.trimmingCharacters(in: CharacterSet.alphanumerics.inverted)
        guard cleaned.count == 6, let rgb = UInt32(cleaned, radix: 16) else { return nil }
        self.init(red: Double(rgb >> 16) / 255.0,
                  green: Double((rgb >> 8) & 0xFF) / 255.0,
                  blue: Double(rgb & 0xFF) / 255.0)
    }
}

enum QRCodeRenderer {
    static func makeImage(from string: String) -> PlatformImage? {
        let context = CIContext()
        let filter = CIFilter.qrCodeGenerator()
        filter.message = Data(string.utf8)
        filter.correctionLevel = "M"
        guard let output = filter.outputImage else { return nil }
        let scaled = output.transformed(by: CGAffineTransform(scaleX: 8, y: 8))
        guard let cgImage = context.createCGImage(scaled, from: scaled.extent) else { return nil }
        #if os(macOS)
        return NSImage(cgImage: cgImage, size: NSSize(width: 200, height: 200))
        #else
        return UIImage(cgImage: cgImage)
        #endif
    }
}

func formatDurationMs(_ ms: Int64) -> String {
    let totalSeconds = max(0, ms / 1000)
    let hours = totalSeconds / 3600
    let minutes = (totalSeconds % 3600) / 60
    let seconds = totalSeconds % 60
    if hours > 0 {
        return String(format: "%d:%02d:%02d", hours, minutes, seconds)
    }
    return String(format: "%d:%02d", minutes, seconds)
}

func formatBytes(_ bytes: Int64) -> String {
    ByteCountFormatter.string(fromByteCount: bytes, countStyle: .file)
}

// Match the desktop hierarchy at the default text size. Preserve Dynamic
// Type on handhelds and scale the same roles for a television.
enum CinlumText {
    case page, section, poster, metadata

    fileprivate var size: CGFloat {
        switch self {
        case .page: return CinlumLayout.tv(24, 44)
        case .section: return CinlumLayout.tv(18, 36)
        case .poster: return CinlumLayout.tv(13, 26)
        case .metadata: return CinlumLayout.tv(11.5, 22)
        }
    }

    fileprivate var weight: Font.Weight {
        switch self {
        case .page, .section: return .bold
        case .poster: return .semibold
        case .metadata: return .regular
        }
    }
}

private struct CinlumTextStyle: ViewModifier {
    @ScaledMetric var size: CGFloat
    let weight: Font.Weight

    init(_ role: CinlumText) {
        _size = ScaledMetric(wrappedValue: role.size, relativeTo: role == .page ? .title2 : .body)
        weight = role.weight
    }

    func body(content: Content) -> some View {
        content.font(.system(size: size, weight: weight))
    }
}

extension View {
    func cinlumText(_ role: CinlumText) -> some View {
        modifier(CinlumTextStyle(role))
    }
}

/// Opt into living-room metrics without changing phone and tablet layouts.
enum CinlumLayout {
    #if os(iOS)
    static let inset: CGFloat = 20
    #else
    static let inset: CGFloat = 28
    #endif

    @ViewBuilder static func adaptiveRow<Content: View>(spacing: CGFloat, @ViewBuilder content: () -> Content) -> some View {
        #if os(iOS)
        VStack(alignment: .leading, spacing: spacing, content: content)
        #else
        HStack(alignment: .top, spacing: spacing, content: content)
        #endif
    }

    static func tv(_ compact: CGFloat, _ television: CGFloat) -> CGFloat {
        #if os(tvOS)
        television
        #else
        compact
        #endif
    }
}

extension View {
    @ViewBuilder func cinlumProminent() -> some View {
        #if os(iOS)
        modifier(PhonePrimaryAction())
        #else
        buttonStyle(.borderedProminent)
        #endif
    }

    @ViewBuilder func cinlumSheetSize(width: CGFloat, height: CGFloat? = nil) -> some View {
        #if os(iOS)
        frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
        #else
        frame(width: width, height: height)
        #endif
    }

    // tvOS draws a light surface under the focused control. Let it choose the
    // corresponding label color instead of forcing the desktop accent over it.
    @ViewBuilder func cinlumControlTint(_ accent: Color) -> some View {
        #if os(tvOS)
        self
        #else
        tint(accent)
        #endif
    }

    @ViewBuilder func cinlumPageTitle(_ title: String) -> some View {
        #if os(tvOS)
        safeAreaInset(edge: .top, spacing: 0) {
            Text(title).cinlumText(.page)
                .foregroundStyle(.primary).frame(maxWidth: .infinity, alignment: .leading)
                .padding(.horizontal, 42).padding(.vertical, 16)
        }
        #else
        navigationTitle(title)
        #endif
    }
}

#if os(tvOS)
/// Protect white titles even when the only artwork is a bright poster.
struct TVArtworkShade: View {
    var body: some View {
        LinearGradient(stops: [
            .init(color: .black.opacity(0.82), location: 0),
            .init(color: .black.opacity(0.62), location: 0.53),
            .init(color: .clear, location: 1)
        ], startPoint: .leading, endPoint: .trailing)
        .allowsHitTesting(false)
    }
}
#endif

#if os(iOS)
private struct PhonePrimaryAction: ViewModifier {
    @Environment(\.colorScheme) var scheme
    @EnvironmentObject var appState: AppState

    func body(content: Content) -> some View {
        content.buttonStyle(.borderedProminent)
            .tint(CinlumTheme.accent(from: appState.settings.accentHex))
            .foregroundStyle(scheme == .dark ? Color.black : Color.white)
            .controlSize(.large)
    }
}
#endif
