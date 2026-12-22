import SwiftUI

struct MobileMediaTitle: View {
    let item: MediaItem
    var centered = false

    private var title: some View {
        Text(item.title)
            .font(.system(.largeTitle, design: .rounded, weight: .heavy))
            .foregroundStyle(.white)
            .lineLimit(centered ? 2 : nil)
            .fixedSize(horizontal: false, vertical: true)
    }

    var body: some View {
        if item.mediaType == .show || item.mediaType == .movie,
           let logo = item.clearLogoUrl.flatMap(URL.init(string:)) {
            AsyncImage(url: logo) { phase in
                if case .success(let image) = phase {
                    image.resizable().scaledToFit()
                        .frame(maxWidth: 260, maxHeight: 76, alignment: centered ? .center : .leading)
                        .accessibilityLabel(item.title)
                } else {
                    title
                }
            }
        } else {
            title
        }
    }
}

struct MobileDetailTitle: View {
    let item: MediaItem
    let badges: MediaBadges

    private var facts: [String] {
        let duration = item.durationMs > 0 ? Duration.milliseconds(item.durationMs)
            .formatted(.units(allowed: [.hours, .minutes], width: .narrow)) : nil
        let resolution = badges.resolution.map { Int($0) == nil ? $0 : $0 + "p" }
        let audio = badges.audioCodec.map { [$0, badges.audioChannels].compactMap { $0 }.joined(separator: " ") }
        return [item.year.map(String.init), item.contentRating, duration, resolution,
                badges.isDolbyVision ? "Dolby Vision" : (badges.isHdr ? "HDR" : nil),
                audio, badges.isAtmos ? "Atmos" : nil].compactMap { $0 }.filter { !$0.isEmpty }
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            MobileMediaTitle(item: item)
            if !facts.isEmpty || item.rating != nil || item.audienceRating != nil {
                ScrollView(.horizontal, showsIndicators: false) {
                    HStack(spacing: 6) {
                        ForEach(Array(facts.enumerated()), id: \.offset) { _, fact in
                            Text(fact)
                                .padding(.horizontal, 10).padding(.vertical, 6)
                                .background(.white.opacity(0.11), in: Capsule())
                        }
                        if let rating = item.audienceRating ?? item.rating {
                            Label(rating.formatted(.number.precision(.fractionLength(1))), systemImage: "star.fill")
                                .foregroundStyle(Color.accentColor)
                                .padding(.horizontal, 4)
                        }
                    }
                    .font(.caption.weight(.semibold))
                    .foregroundStyle(.white)
                }
                .scrollBounceBehavior(.basedOnSize)
            }
            if !item.genres.isEmpty {
                Text(item.genres.prefix(4).joined(separator: "  ·  "))
                    .font(.subheadline)
                    .foregroundStyle(.white.opacity(0.75))
            }
        }
        .accessibilityAddTraits(.isHeader)
    }
}

struct SeasonPicker: View {
    let seasons: [MediaItem]
    let selected: MediaItem
    let select: (MediaItem) -> Void
    let showDetails: () -> Void

    var body: some View {
        VStack(alignment: .leading, spacing: 4) {
            HStack {
                Text("Episodes").cinlumText(.section)
                Spacer()
                Button(action: showDetails) {
                    HStack(spacing: 4) {
                        Text("Season details")
                        Image(systemName: "chevron.forward").font(.caption.bold())
                    }
                    .font(.subheadline.weight(.semibold))
                    .frame(minHeight: 44)
                }
                .accessibilityIdentifier("detail.season.details")
            }
            .padding(.horizontal, CinlumLayout.inset)

            ScrollViewReader { reader in
                ScrollView(.horizontal, showsIndicators: false) {
                    HStack(spacing: 8) {
                        ForEach(seasons, id: \.scopedID) { option in
                            let active = option.scopedID == selected.scopedID
                            Button { select(option) } label: {
                                Text(option.title)
                                    .font(.subheadline.weight(active ? .bold : .medium))
                                    .foregroundStyle(active ? Color.black : Color.primary)
                                    .padding(.horizontal, 16).padding(.vertical, 9)
                                    .background(active ? Color.accentColor : Color.secondary.opacity(0.12), in: Capsule())
                                    .frame(minHeight: 44)
                                    .contentShape(Rectangle())
                            }
                            .buttonStyle(.plain)
                            .accessibilityAddTraits(active ? .isSelected : [])
                            .id(option.scopedID)
                        }
                    }
                    .padding(.horizontal, CinlumLayout.inset)
                }
                .onAppear { reader.scrollTo(selected.scopedID, anchor: .center) }
                .onChange(of: selected.scopedID) { _, id in reader.scrollTo(id) }
            }
        }
    }
}
