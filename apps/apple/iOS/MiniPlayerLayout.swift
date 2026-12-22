import Foundation

struct MiniPlayerLayout {
    let size: CGSize
    let trailingInset: CGFloat = 12
    let bottomInset: CGFloat
    let besideTab: Bool
    private let gap: CGFloat = 10

    // Keep this stable so showing all tabs at the end of a list neither
    // shifts the user's scroll position nor covers the last row.
    var scrollMargin: CGFloat { size.height + 2 * gap }

    init(compactHeight: Bool, barHeight: CGFloat, spaceBesideTab: CGFloat = 0) {
        size = compactHeight ? CGSize(width: 176, height: 99) : CGSize(width: 224, height: 126)
        besideTab = spaceBesideTab >= size.width + trailingInset + gap
        bottomInset = besideTab ? 0 : max(0, barHeight) + gap
    }

    // Only a control confined to the leading half leaves the trailing side
    // available. A centered bar can still be quite narrow in landscape.
    static func trailingSpace(beside controls: CGRect, in safeArea: CGRect, rightToLeft: Bool) -> CGFloat {
        guard !controls.isEmpty, controls.intersects(safeArea) else { return 0 }
        if rightToLeft {
            return controls.minX > safeArea.midX ? controls.minX - safeArea.minX : 0
        }
        return controls.maxX < safeArea.midX ? safeArea.maxX - controls.maxX : 0
    }
}
