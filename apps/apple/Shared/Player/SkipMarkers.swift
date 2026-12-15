import Foundation

extension AppSettings {
    func skipMode(for kind: MarkerKind) -> SkipMode {
        switch kind {
        case .intro: return skipIntroMode ?? (autoSkipIntro ? .autoSkip : .showButton)
        case .recap: return skipRecapMode ?? .showButton
        case .credits: return skipCreditsMode ?? (autoSkipCredits ? .autoSkip : .showButton)
        case .openingChapter:
            // A generic opening can contain both recap and story. It is always
            // a manual choice, matching stable, even when automatic skip is on.
            return skipMode(for: .intro) == .disabled && skipMode(for: .recap) == .disabled ? .disabled : .showButton
        case .commercial: return .showButton
        }
    }
}

extension MarkerKind {
    var skipLabel: String {
        switch self {
        case .intro: return "Skip Intro"
        case .recap: return "Skip Recap"
        case .credits: return "Skip Credits"
        case .commercial: return "Skip Commercials"
        case .openingChapter: return "Skip Opening"
        }
    }
    var skippedLabel: String {
        switch self {
        case .intro: return "Skipped Intro"
        case .recap: return "Skipped Recap"
        case .credits: return "Skipped Credits"
        case .commercial: return "Skipped Commercials"
        case .openingChapter: return "Skipped Opening"
        }
    }
}

/// A live playback item may keep changing duration. Only its first usable sample
/// should revise the chapter boundaries computed for this item.
struct MarkerRuntime {
    private(set) var resolved: Int64 = 0
    private var sampled = false

    mutating func beginItem() { sampled = false }

    mutating func didResolve(_ duration: Int64) { resolved = duration }

    mutating func needsResolution(_ duration: Int64) -> Bool {
        guard !sampled, duration > 0 else { return false }
        sampled = true
        return duration != resolved
    }
}

/// Resolve server markers and explicit chapter names. When an episode has no
/// detected opening marker, offer its short first chapter as a manual boundary.
enum SkipMarkers {
    static func resolve(chapters: [Chapter], embedded: [Chapter], markers: [MediaMarker],
                        durationMs: Int64, isEpisode: Bool) -> [MediaMarker] {
        var result = resolve(chapters: chapters, markers: markers, durationMs: durationMs, isEpisode: isEpisode)
        guard !embedded.isEmpty else { return result }
        let knownKinds = Set(result.map(\.kind))
        let fromFile = resolve(chapters: embedded, markers: markers, durationMs: durationMs, isEpisode: isEpisode)
        result += fromFile.filter { !knownKinds.contains($0.kind) }
        if result.contains(where: { $0.kind == .recap || $0.kind == .intro }) {
            result.removeAll { $0.kind == .openingChapter }
        }
        return result.sorted { $0.startMs < $1.startMs }
    }

    static func resolve(chapters: [Chapter], markers: [MediaMarker], durationMs: Int64, isEpisode: Bool) -> [MediaMarker] {
        let chapters = chapters.filter { $0.startMs >= 0 && ($0.endMs == 0 || $0.endMs > $0.startMs) }.sorted { $0.startMs < $1.startMs }
        let runtime = durationMs > 0 ? durationMs : (chapters.map(\.endMs).max() ?? 0)
        var result = markers.filter {
            $0.startMs >= 0 && $0.endMs > $0.startMs && (durationMs <= 0 || $0.startMs < durationMs)
        }
        let serverKinds = Set(result.map(\.kind))
        for (index, chapter) in chapters.enumerated() {
            let boundary = chapter.endMs > chapter.startMs ? chapter.endMs : (index + 1 < chapters.count ? chapters[index + 1].startMs : runtime)
            let end = min(boundary, runtime)
            guard end > chapter.startMs else { continue }
            let length = end - chapter.startMs
            guard length >= 5_000 else { continue }
            let title = chapter.title.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
            let kind: MarkerKind?
            if title == "recap" || title == "rückblick" || title.hasPrefix("previously on") {
                kind = length <= 300_000 && chapter.startMs < runtime / 4 ? .recap : nil
            } else if matches(title, #"^(?:intro(?:duction)?|opening(?: credits)?|vorspann|op)(?:\s?\d+)?$"#) {
                kind = length <= 180_000 && chapter.startMs < runtime / 2 ? .intro : nil
            } else if matches(title, #"^(?:outro|(?:(?:end|ending|closing|final) )?credits?|abspann|ed)(?:\s?\d+)?$"#) {
                kind = chapter.startMs >= runtime / 4 * 3 + (runtime % 4) * 3 / 4 ? .credits : nil
            } else { kind = nil }
            if let kind, !serverKinds.contains(kind) {
                result.append(MediaMarker(kind: kind, startMs: chapter.startMs, endMs: end))
            }
        }
        if result.contains(where: { $0.kind == .recap || $0.kind == .intro }) {
            result.removeAll { $0.kind == .openingChapter }
        } else if isEpisode, chapters.count >= 2, runtime >= 900_000, let first = chapters.first, first.startMs == 0 {
            let end = first.endMs > 0 ? first.endMs : chapters[1].startMs
            let generic = first.title.isEmpty || matches(first.title.lowercased(), #"^(?:chapter|kapitel)(?:\s*\d+)?$|^\d+$|^\d{1,2}:\d{2}(?::\d{2})?(?:\.\d+)?$"#)
            if generic && end >= 5_000 && end <= 300_000 && end < runtime / 4 && !result.contains(where: { $0.kind == .openingChapter }) {
                result.append(MediaMarker(kind: .openingChapter, startMs: 0, endMs: end))
            }
        }
        return result.sorted { $0.startMs < $1.startMs }
    }

    static func active(at position: Int64, markers: [MediaMarker], settings: AppSettings) -> MediaMarker? {
        var dismissed = Set<MediaMarker>()
        return active(at: position, markers: markers, settings: settings, dismissed: &dismissed)
    }

    static func active(at position: Int64, markers: [MediaMarker], settings: AppSettings,
                       dismissed: inout Set<MediaMarker>) -> MediaMarker? {
        func containsPosition(_ marker: MediaMarker) -> Bool {
            position >= marker.startMs && position < marker.endMs
        }
        dismissed = dismissed.filter(containsPosition)
        return markers.first {
            containsPosition($0) && !dismissed.contains($0) && settings.skipMode(for: $0.kind) != .disabled
        }
    }

    private static func matches(_ text: String, _ pattern: String) -> Bool {
        text.range(of: pattern, options: .regularExpression) != nil
    }
}
