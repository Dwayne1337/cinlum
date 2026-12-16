import SwiftUI
#if os(macOS)
import AppKit
public typealias PlatformImage = NSImage
#else
import UIKit
public typealias PlatformImage = UIImage
#endif

enum PlatformPasteboard {
    static var isSupported: Bool {
        #if os(tvOS)
        return false
        #else
        return true
        #endif
    }

    static func copy(_ string: String) {
        #if os(macOS)
        NSPasteboard.general.clearContents()
        NSPasteboard.general.setString(string, forType: .string)
        #elseif os(iOS)
        UIPasteboard.general.string = string
        #endif
    }

    static func readString() -> String? {
        #if os(macOS)
        return NSPasteboard.general.string(forType: .string)
        #elseif os(iOS)
        return UIPasteboard.general.string
        #else
        return nil
        #endif
    }
}

enum PlatformURL {
    @MainActor
    static func open(_ url: URL) {
        #if os(macOS)
        NSWorkspace.shared.open(url)
        #else
        UIApplication.shared.open(url)
        #endif
    }
}

enum PlatformDevice {
    @MainActor
    static var defaultDisplayName: String {
        #if os(macOS)
        return NSFullUserName()
        #else
        return UIDevice.current.name
        #endif
    }
}

enum PlatformWindow {
    @MainActor
    static func toggleFullscreen() {
        #if os(macOS)
        NSApp.keyWindow?.toggleFullScreen(nil)
        #endif
    }
}

extension Image {
    init(platformImage: PlatformImage) {
        #if os(macOS)
        self.init(nsImage: platformImage)
        #else
        self.init(uiImage: platformImage)
        #endif
    }
}

struct CinlumCardBox<Content: View>: View {
    let title: String
    @ViewBuilder let content: () -> Content

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            Text(title)
                .font(.system(size: CinlumLayout.tv(14, 30), weight: .bold))
            content()
        }
        .padding(18)
        .frame(maxWidth: .infinity, alignment: .leading)
        #if os(iOS)
        .background(Color(uiColor: .secondarySystemBackground), in: RoundedRectangle(cornerRadius: 14, style: .continuous))
        #else
        .background(Color.white.opacity(0.045), in: RoundedRectangle(cornerRadius: 14, style: .continuous))
        #endif
        .overlay(
            RoundedRectangle(cornerRadius: 14, style: .continuous)
                .strokeBorder(.white.opacity(0.08), lineWidth: 1)
        )
    }
}

struct CinlumSlider: View {
    @Binding var value: Double
    let range: ClosedRange<Double>

    var body: some View {
        #if os(tvOS)
        let span = max(0.0001, range.upperBound - range.lowerBound)
        let fraction = max(0, min(1, (value - range.lowerBound) / span))
        let increment = span > 1000 ? min(10_000, span / 10) : span / 20
        HStack(spacing: 12) {
            Button {
                value = max(range.lowerBound, value - increment)
            } label: { Image(systemName: "minus").accessibilityLabel("Decrease") }
            ProgressView(value: fraction)
            Button {
                value = min(range.upperBound, value + increment)
            } label: { Image(systemName: "plus").accessibilityLabel("Increase") }
        }
        .buttonStyle(.plain)
        .accessibilityValue(Text(fraction, format: .percent))
        #else
        Slider(value: $value, in: range)
        #endif
    }
}

struct CinlumStepper<V: Strideable & BinaryInteger>: View {
    let label: String
    @Binding var value: V
    let range: ClosedRange<V>
    let step: V.Stride

    static func adjusted(_ value: V, by step: V.Stride, in range: ClosedRange<V>) -> V {
        let current = min(range.upperBound, max(range.lowerBound, value))
        let bound = step < 0 ? range.lowerBound : range.upperBound
        let remaining = current.distance(to: bound)
        return step.magnitude >= remaining.magnitude ? bound : current.advanced(by: step)
    }

    var body: some View {
        #if os(tvOS)
        HStack {
            if !label.isEmpty { Text(label) }
            Spacer()
            Button("-") {
                value = Self.adjusted(value, by: -step, in: range)
            }
            .buttonStyle(.bordered)
            Button("+") {
                value = Self.adjusted(value, by: step, in: range)
            }
            .buttonStyle(.bordered)
        }
        #else
        Stepper(label, value: $value, in: range, step: step)
        #endif
    }
}

extension View {
    @ViewBuilder
    func cinlumFieldStyle() -> some View {
        #if os(tvOS)
        self.textFieldStyle(.plain)
        #elseif os(iOS)
        self.textFieldStyle(.plain)
            .padding(.horizontal, 14)
            .padding(.vertical, 12)
            .frame(minHeight: 50)
            .background(.primary.opacity(0.055), in: RoundedRectangle(cornerRadius: 13))
            .overlay {
                RoundedRectangle(cornerRadius: 13)
                    .strokeBorder(.primary.opacity(0.13))
                    .allowsHitTesting(false)
            }
        #else
        self.textFieldStyle(.roundedBorder)
        #endif
    }

    @ViewBuilder
    func cinlumButtonToggleStyle() -> some View {
        #if os(tvOS)
        self
        #else
        self.toggleStyle(.button)
        #endif
    }

    @ViewBuilder
    func cinlumTextSelectable() -> some View {
        #if os(tvOS)
        self
        #else
        self.textSelection(.enabled)
        #endif
    }

    @ViewBuilder
    func cinlumPopoverOrSheet<Content: View>(
        isPresented: Binding<Bool>,
        @ViewBuilder content: @escaping () -> Content
    ) -> some View {
        #if os(tvOS)
        self.sheet(isPresented: isPresented, content: content)
        #elseif os(iOS)
        self.sheet(isPresented: isPresented) {
            NavigationStack {
                ScrollView { content() }
                    .toolbar {
                        ToolbarItem(placement: .confirmationAction) {
                            Button("Done") { isPresented.wrappedValue = false }
                        }
                    }
            }
            .presentationBackground(Color(uiColor: .secondarySystemBackground))
            .presentationDetents([.medium, .large])
        }
        #else
        self.popover(isPresented: isPresented, content: content)
        #endif
    }
}

extension View {
    /// Apply to scroll content so the scroller floats over artwork instead of
    /// reserving an opaque strip when macOS uses the legacy scrollbar style.
    @ViewBuilder func blendedScrollbars() -> some View {
        #if os(macOS)
        self.background(BlendedScrollbars())
        #else
        self
        #endif
    }
}

#if os(macOS)
private struct BlendedScrollbars: NSViewRepresentable {
    @Environment(\.colorScheme) private var colorScheme

    func makeNSView(context: Context) -> ScrollbarBlendView {
        let view = ScrollbarBlendView()
        view.lightKnob = colorScheme == .dark
        return view
    }

    func updateNSView(_ view: ScrollbarBlendView, context: Context) {
        view.lightKnob = colorScheme == .dark
        view.configure()
    }
}

private final class ScrollbarBlendView: NSView {
    var lightKnob = true

    override func viewDidMoveToWindow() {
        super.viewDidMoveToWindow()
        configure()
    }

    override func viewDidMoveToSuperview() {
        super.viewDidMoveToSuperview()
        configure()
    }

    override func hitTest(_ point: NSPoint) -> NSView? { nil }

    func configure() {
        DispatchQueue.main.async { [weak self] in
            guard let self, let scrollView = findScrollView() else { return }
            if !(scrollView.verticalScroller is ContentScroller), let previous = scrollView.verticalScroller {
                let scroller = ContentScroller()
                scroller.target = previous.target
                scroller.action = previous.action
                scroller.controlSize = previous.controlSize
                scrollView.verticalScroller = scroller
            }
            scrollView.scrollerStyle = .overlay
            scrollView.autohidesScrollers = true
            scrollView.drawsBackground = false
            scrollView.contentView.drawsBackground = false
            scrollView.scrollerKnobStyle = lightKnob ? .light : .dark
        }
    }

    private func findScrollView() -> NSScrollView? {
        if let scroll = enclosingScrollView { return scroll }
        // SwiftUI can mount background representables beside the scroll host
        // rather than inside its clip view. Resolve that nearby host as well.
        func verticalScroll(in view: NSView) -> NSScrollView? {
            if let scroll = view as? NSScrollView,
               scroll.bounds.width > 350,
               scroll.hasVerticalScroller || (scroll.documentView?.bounds.height ?? 0) > scroll.contentView.bounds.height {
                return scroll
            }
            return view.subviews.lazy.compactMap { verticalScroll(in: $0) }.first
        }
        var ancestor = superview
        while let view = ancestor {
            if let scroll = verticalScroll(in: view) { return scroll }
            ancestor = view.superview
        }
        return nil
    }
}

private final class ContentScroller: NSScroller {
    override class var isCompatibleWithOverlayScrollers: Bool { true }
    override func drawKnobSlot(in slotRect: NSRect, highlight flag: Bool) {
        // Keep artwork visible behind the thumb, including while hovered.
    }

}
#endif

private struct SceneBackdropKey: EnvironmentKey { static let defaultValue = false }
extension EnvironmentValues {
    var usesSceneBackdrop: Bool {
        get { self[SceneBackdropKey.self] }
        set { self[SceneBackdropKey.self] = newValue }
    }
}
