import AVFoundation
import MediaToolbox

/// AVAudioSession is shared with music. Only the current video may release
/// a temporary channel limit when the previous overlay disappears.
@MainActor
enum TVAudioOutput {
    private static var request: (owner: ObjectIdentifier, previous: Int)?

    static func begin(_ player: AVPlayer, settings: AppSettings) {
        let session = AVAudioSession.sharedInstance()
        if let request { restore(request.previous, on: session) }
        request = nil
        guard !settings.audioPassthrough, settings.audioChannelLimit != .auto else { return }
        let limit = settings.audioChannelLimit == .stereo ? 2 : 6
        let previous = session.preferredOutputNumberOfChannels
        guard session.maximumOutputNumberOfChannels > limit,
              (try? session.setPreferredOutputNumberOfChannels(limit)) != nil else { return }
        request = (ObjectIdentifier(player), previous)
    }

    static func end(_ player: AVPlayer) {
        guard let current = request, current.owner == ObjectIdentifier(player) else { return }
        restore(current.previous, on: .sharedInstance())
        request = nil
    }

    private static func restore(_ previous: Int, on session: AVAudioSession) {
        let maximum = session.maximumOutputNumberOfChannels
        guard maximum > 0 else { return }
        try? session.setPreferredOutputNumberOfChannels(previous > 0 ? min(previous, maximum) : maximum)
    }
}

/// Boost the discrete center before AVPlayer folds a multichannel file into stereo.
/// HLS and tracks with unknown or changing channel order keep the system mix.
enum DialogueMix {
    static func make(for asset: AVAsset) async -> AVAudioMix? {
        guard let tracks = try? await asset.loadTracks(withMediaType: .audio) else { return nil }
        var inputs = [AVAudioMixInputParameters]()
        for track in tracks {
            guard let formats = try? await track.load(.formatDescriptions), formats.count == 1,
                  let layout = CMAudioFormatDescriptionGetChannelLayout(formats[0], sizeOut: nil)?.pointee.mChannelLayoutTag,
                  let index = PlaybackOutput.centerIndex(layout),
                  let tap = tap(center: index, channels: Int(layout & 0xffff)) else { continue }
            let input = AVMutableAudioMixInputParameters(track: track)
            input.audioTapProcessor = tap
            inputs.append(input)
        }
        guard !inputs.isEmpty else { return nil }
        let mix = AVMutableAudioMix()
        mix.inputParameters = inputs
        return mix
    }

    private struct Format {
        let center: Int
        let channels: Int
        var compatible = false
    }

    private static func tap(center: Int, channels: Int) -> MTAudioProcessingTap? {
        var format = Format(center: center, channels: channels)
        return withUnsafeMutablePointer(to: &format) { source in
            var callbacks = MTAudioProcessingTapCallbacks(version: kMTAudioProcessingTapCallbacksVersion_0,
                clientInfo: source, init: { _, info, storage in
                    // The initializer runs synchronously. Each tap owns its copy.
                    let state = UnsafeMutablePointer<Format>.allocate(capacity: 1)
                    state.initialize(to: info!.assumingMemoryBound(to: Format.self).pointee)
                    storage.pointee = UnsafeMutableRawPointer(state)
                }, finalize: { tap in
                    let state = MTAudioProcessingTapGetStorage(tap).assumingMemoryBound(to: Format.self)
                    state.deinitialize(count: 1)
                    state.deallocate()
                }, prepare: { tap, _, description in
                    let state = MTAudioProcessingTapGetStorage(tap).assumingMemoryBound(to: Format.self)
                    let audio = description.pointee
                    let planar = audio.mFormatFlags & kAudioFormatFlagIsNonInterleaved != 0
                    state.pointee.compatible = audio.mFormatID == kAudioFormatLinearPCM &&
                        audio.mBytesPerFrame == (planar ? 1 : audio.mChannelsPerFrame) * 4 &&
                        audio.mFormatFlags & kAudioFormatFlagIsBigEndian == 0 &&
                        audio.mFormatFlags & kAudioFormatFlagIsFloat != 0 && audio.mBitsPerChannel == 32 &&
                        audio.mChannelsPerFrame == state.pointee.channels
                }, unprepare: nil, process: { tap, count, _, list, produced, flags in
                    guard MTAudioProcessingTapGetSourceAudio(tap, count, list, flags, nil, produced) == noErr else {
                        produced.pointee = 0
                        return
                    }
                    let state = MTAudioProcessingTapGetStorage(tap).assumingMemoryBound(to: Format.self).pointee
                    guard state.compatible, produced.pointee > 0 else { return }
                    let buffers = UnsafeMutableAudioBufferListPointer(list)
                    let planar = buffers.count == state.channels
                    guard planar || buffers.count == 1 else { return }
                    let buffer = buffers[planar ? state.center : 0]
                    let stride = planar ? 1 : state.channels
                    guard buffer.mNumberChannels == stride, let data = buffer.mData else { return }
                    let length = min(Int(buffer.mDataByteSize) / MemoryLayout<Float>.size, produced.pointee * stride)
                    PlaybackOutput.boostCenter(UnsafeMutableBufferPointer(start: data.assumingMemoryBound(to: Float.self),
                        count: length), center: planar ? 0 : state.center, stride: stride)
                })
            var result: MTAudioProcessingTap?
            guard MTAudioProcessingTapCreate(nil, &callbacks, kMTAudioProcessingTapCreationFlag_PreEffects,
                                              &result) == noErr else { return nil }
            return result
        }
    }
}
