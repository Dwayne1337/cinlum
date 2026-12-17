import SwiftUI

struct MusicMiniPlayerView: View {
    @ObservedObject var music: MusicPlayerEngine
    @EnvironmentObject private var appState: AppState

    var body: some View {
        if let track = music.currentTrack {
            HStack(spacing: 14) {
                // Artwork
                Group {
                    if let thumb = track.thumbUrl, let url = URL(string: thumb) {
                        AsyncImage(url: url) { img in
                            img.resizable().aspectRatio(contentMode: .fill)
                        } placeholder: {
                            Color.gray.opacity(0.2)
                        }
                    } else {
                        Image(systemName: "music.note")
                            .frame(maxWidth: .infinity, maxHeight: .infinity)
                            .background(.quaternary)
                    }
                }
                .frame(width: 44, height: 44)
                .cornerRadius(8)

                VStack(alignment: .leading, spacing: 2) {
                    Text(track.title)
                        .font(.system(size: 13, weight: .semibold))
                        .lineLimit(1)
                    if let error = music.playbackError {
                        Text(error).font(.caption).foregroundStyle(.red)
                        Button("Retry", action: music.retry)
                    }
                    Text(track.grandparentTitle ?? track.subtitle ?? "Unknown Artist")
                        .font(.system(size: 11))
                        .foregroundStyle(.secondary)
                        .lineLimit(1)
                }
                #if !os(iOS)
                .frame(width: 180, alignment: .leading)
                #endif
                .onTapGesture { music.showNowPlayingSheet = true }

                Spacer()

                HStack(spacing: 16) {
                    Button(action: music.previousTrack) {
                        Image(systemName: "backward.fill")
                    }
                    .buttonStyle(.plain)

                    Button(action: music.togglePlayPause) {
                        Image(systemName: music.isPlaying ? "pause.circle.fill" : "play.circle.fill")
                            .font(.system(size: 28))
                    }
                    .buttonStyle(.plain)

                    Button(action: music.nextTrack) {
                        Image(systemName: "forward.fill")
                    }
                    .buttonStyle(.plain)
                }

                #if !os(iOS)
                // Scrubber
                HStack(spacing: 8) {
                    Text(formatDurationMs(music.currentTimeMs))
                        .font(.caption2.monospacedDigit())
                        .foregroundStyle(.secondary)
                    CinlumSlider(
                        value: Binding(get: { Double(music.currentTimeMs) }, set: { music.seek(toMs: Int64($0)) }),
                        range: 0...max(1, Double(music.durationMs))
                    )
                    .frame(width: 180)
                    .tint(CinlumTheme.accent(from: appState.settings.accentHex))
                    Text(formatDurationMs(music.durationMs))
                        .font(.caption2.monospacedDigit())
                        .foregroundStyle(.secondary)
                }

                Spacer()

                #endif
                HStack(spacing: 12) {
                    #if !os(iOS)
                    Button { music.showNowPlayingSheet = true } label: {
                        Image(systemName: "quote.bubble")
                    }
                    .buttonStyle(.plain)
                    .help("Now Playing, Lyrics & Queue")

                    #endif
                    Button(action: music.stop) {
                        Image(systemName: "xmark")
                    }
                    .buttonStyle(.plain)
                }
            }
            .padding(.horizontal, 18)
            .padding(.vertical, 10)
            .background(CinlumTheme.surface(for: appState.settings.themeMode))
            .overlay(Divider(), alignment: .top)
            .sheet(isPresented: $music.showNowPlayingSheet) {
                MusicNowPlayingSheet(music: music)
            }
        }
    }
}

struct MusicNowPlayingSheet: View {
    @ObservedObject var music: MusicPlayerEngine
    @Environment(\.dismiss) private var dismiss
    @EnvironmentObject private var appState: AppState
    @Environment(\.playbackScene) private var scene
    @State private var mixTask: Task<Void, Never>?
    @State private var selectedTab = 0

    var body: some View {
        VStack(spacing: 16) {
            HStack {
                #if !os(iOS)
                Text("Now Playing").font(.title3.bold())
                #endif
                Spacer()
                Picker("", selection: $selectedTab) {
                    Text("Lyrics").tag(0)
                    Text("Queue (\(music.queue.count))").tag(1)
                }
                .pickerStyle(.segmented)
                .frame(width: 220)
                Button("Close") { dismiss() }
            }

            CinlumLayout.adaptiveRow(spacing: 14) {
                // Left: artwork + controls
                VStack(spacing: 14) {
                    if let thumb = music.currentTrack?.thumbUrl, let url = URL(string: thumb) {
                        AsyncImage(url: url) { img in
                            img.resizable().aspectRatio(contentMode: .fill)
                        } placeholder: {
                            Color.gray.opacity(0.2)
                        }
                        #if os(iOS)
                        .frame(width: 108, height: 108)
                        #else
                        .frame(width: 240, height: 240)
                        #endif
                        .cornerRadius(16)
                        .shadow(radius: 16)
                    }
                    Text(music.currentTrack?.title ?? "")
                        .font(.headline)
                    Text(music.currentTrack?.grandparentTitle ?? music.currentTrack?.subtitle ?? "")
                        .font(.subheadline)
                        .foregroundStyle(.secondary)

                    #if os(iOS)
                    CinlumSlider(value: Binding(get: { Double(music.currentTimeMs) }, set: { music.seek(toMs: Int64($0)) }), range: 0...max(1, Double(music.durationMs)))
                    #endif
                    if let current = music.currentTrack {
                        Button("Start Instant Mix", systemImage: "sparkles") {
                            mixTask?.cancel()
                            mixTask = appState.startInstantMix(for: current, scene: scene)
                        }
                        .buttonStyle(.bordered)
                    }
                }
                #if os(iOS)
                .frame(maxWidth: .infinity)
                #else
                .frame(width: 260)
                #endif

                Divider()

                // Right: Lyrics or Queue
                if selectedTab == 0 {
                    switch music.lyrics {
                    case .idle:
                        Button("Load Lyrics", action: music.loadLyrics)
                    case .loading:
                        ProgressView("Loading Lyrics…")
                    case .failed:
                        VStack {
                            Text("Couldn’t load lyrics.")
                            Button("Retry", action: music.loadLyrics)
                        }
                    case .loaded(let lines) where lines.isEmpty:
                        ContentUnavailableView("No Lyrics Available", systemImage: "music.mic", description: Text("Your server did not provide lyrics for this track."))
                    case .loaded(let lines):
                        ScrollView {
                            VStack(alignment: .leading, spacing: 10) {
                                ForEach(Array(lines.enumerated()), id: \.offset) { _, line in
                                    let isActive = line.timestampMs.map { abs($0 - music.currentTimeMs) < 3500 } ?? false
                                    Text(line.text)
                                        .font(.system(size: isActive ? 18 : 15, weight: isActive ? .bold : .regular))
                                        .foregroundStyle(isActive ? .primary : .secondary)
                                }
                            }
                            .frame(maxWidth: .infinity, alignment: .leading)
                            .padding()
                        }
                    }
                } else {
                    List {
                        ForEach(Array(music.queue.enumerated()), id: \.offset) { idx, track in
                            Button {
                                music.selectQueueEntry(idx)
                            } label: {
                                HStack {
                                    if idx == music.currentIndex {
                                        Image(systemName: "speaker.wave.2.fill").foregroundStyle(.tint)
                                    }
                                    VStack(alignment: .leading) {
                                        Text(track.title).fontWeight(idx == music.currentIndex ? .bold : .regular)
                                        Text(track.grandparentTitle ?? "").font(.caption).foregroundStyle(.secondary)
                                    }
                                    Spacer()
                                    Text(formatDurationMs(track.durationMs)).font(.caption.monospacedDigit()).foregroundStyle(.secondary)
                                }
                                .contentShape(Rectangle())
                            }
                            #if !os(tvOS)
                            .buttonStyle(.plain)
                            #endif
                        }
                        .onDelete(perform: music.removeFromQueue)
                        .onMove(perform: music.moveInQueue)
                    }
                }
            }
        }
        .padding(20)
        .cinlumSheetSize(width: 720, height: 480)
        .onDisappear { mixTask?.cancel() }
    }
}
