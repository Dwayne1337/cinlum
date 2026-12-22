import SwiftUI

extension LibraryKind {
    var libraryIcon: String {
        switch self {
        case .movies: return "film"
        case .shows: return "tv"
        case .music: return "music.note"
        case .homeVideos: return "video"
        case .photos: return "photo.on.rectangle"
        case .collections: return "rectangle.stack"
        case .playlists: return "list.bullet"
        case .mixed: return "square.grid.2x2"
        }
    }
}

/// The server and account belong in the caption, never in the library name.
struct LibraryLabel: View {
    @EnvironmentObject private var appState: AppState
    let library: LibrarySection
    var recent = false
    var customization = false
    var selected = false

    private var caption: String {
        let source = appState.librarySource(library)
        if customization {
            let provider = String(describing: library.serverType).capitalized
            return source.localizedCaseInsensitiveContains(provider) ? source : "\(provider) · \(source)"
        }
        guard recent else { return source }
        return appState.servers.count > 1 ? "Recently added · \(source)" : "Recently added"
    }

    var body: some View {
        HStack(spacing: 10) {
            Image(systemName: library.kind.libraryIcon)
                .font(.headline).frame(width: 24)
                // The selected sidebar row already uses the accent as its background.
                .foregroundStyle(selected ? AnyShapeStyle(.primary) : AnyShapeStyle(.tint))
            VStack(alignment: .leading, spacing: 2) {
                Group {
                    if recent && !customization {
                        Text(library.title).cinlumText(.section)
                    } else {
                        Text(library.title).font((customization ? Font.subheadline : .body).weight(.semibold))
                    }
                }
                    .lineLimit(customization ? nil : 2).truncationMode(.middle)
                Text(caption).font(.caption).foregroundStyle(.primary.opacity(selected ? 1 : 0.7))
                    .lineLimit(customization ? nil : 1).truncationMode(.middle)
            }
        }
        .multilineTextAlignment(.leading)
        .frame(maxWidth: .infinity, alignment: .leading)
        .accessibilityElement(children: .ignore)
        .accessibilityLabel((recent ? "Recently added · " : "") + "\(library.title) · \(appState.librarySource(library))")
    }
}
