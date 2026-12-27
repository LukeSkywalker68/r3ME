// A stand-in for the Silo app on an Apple TV, for scripts/silo-remote-interop.sh: it speaks through Silo's own message
// types, framing and encryption settings, which the script compiles in from silo-apple, and answers as that app's
// receiver does (TVControlReceiver.swift). It listens on this Mac alone and announces itself to nobody.
// Usage: tv <port> <server identity>

import Foundation
import Network

// What Silo's files refer to and the app has elsewhere.
struct ServerEndpoint: Codable, Hashable, Sendable { var url: String; var kind: String }
enum PairingMessage: Codable, Sendable { case none }
struct SiloControlSealedChannel: SiloFrameSealing { // a Roku's, never used here
    var openingFrame: Data { Data() }
    var isKeyed: Bool { true }
    mutating func receiveOpening(_ body: Data) throws {}
    mutating func seal(_ payload: Data) throws -> Data { payload }
    mutating func open(_ body: Data) throws -> Data { body }
}
enum ServerRegistry {
    static func normalize(url: String) -> String { url }
    static func serverId(for url: String) -> String { Data(url.utf8).base64EncodedString() }
}

let port = NWEndpoint.Port(rawValue: UInt16(CommandLine.arguments[1])!)!
let identity = CommandLine.arguments[2]
func log(_ text: String) { print(text); fflush(stdout) }

@MainActor
final class Receiver {
    var playing = true, time = 100.0, audio: Int64 = 1, subtitle: Int64?, session: String? = "session-1"
    var controllers: [ObjectIdentifier: SiloControlSession] = [:]

    func state(_ revision: Int64) -> SiloControlMessage {
        let track = { (kind: String, id: Int64, title: String) in SiloControlTrack(kind: kind, trackId: id, title: title, detail: nil) }
        return .state(SiloControlPlaybackState(
            contentId: session == nil ? nil : "film-1", sessionId: session, title: session == nil ? "Ready" : "Arrival", subtitle: nil,
            isPlaying: playing && session != nil, isLoading: false, isBuffering: false, currentTime: time, duration: 6960,
            audioTracks: [track("audio", 1, "English"), track("audio", 2, "Dutch")], subtitleTracks: [track("subtitle", 7, "English"), track("subtitle", 9, "Dutch")],
            selectedAudioTrackId: audio, selectedSubtitleTrackId: subtitle, qualityOptions: [], activeQualityId: "auto", isQualitySwitching: false,
            playbackSpeed: 1, videoGravity: "fit", hdrEnabled: true, supportsVideoGravity: true, volume: 1, isMuted: false,
            hasNextEpisode: false, nextEpisodeTitle: nil, error: nil,
            contextActions: [SiloControlContextAction(id: "intro-1", name: "skip_intro", remainingSeconds: nil)], revision: revision))
    }

    func serve(_ connection: NWConnection) async {
        let link = SiloControlSession(connection: connection)
        let stream = await link.open()
        var authorized = false, missed = 0, revision: Int64 = 0
        try? await link.send(.hello(SiloControlHello(role: .tv, deviceName: "Living room", deviceId: "tv-1", serverId: "someone", serverName: "Home",
            supportedVersions: SiloControlProtocol.supportedVersions, serverIdentity: identity, features: SiloControlFeature.receiverFeatures)))
        let beat = Task { @MainActor in
            while !Task.isCancelled {
                try? await Task.sleep(for: .milliseconds(500))
                if authorized { if playing { time += 0.5 }; revision += 1; link.enqueue(state(revision)) }
                if revision % 6 == 5 { missed += 1; if missed > 3 { log("heartbeat lost"); await link.close() }; link.enqueue(.ping) }
            }
        }
        do {
            for try await message in stream {
                switch message {
                case .hello(let hello):
                    log("hello \(hello.deviceName) kind=\(hello.clientKind ?? "-") passive=\(hello.passive == true) v=\(hello.supportedVersions) features=\((hello.features ?? []).joined(separator: ","))")
                    guard hello.role == .phone, SiloControlProtocol.negotiatedVersion(with: hello.supportedVersions) == 2, hello.serverId?.isEmpty == false else {
                        link.enqueue(.error(SiloControlErrorMessage(code: "version_unsupported", message: "Update Silo on both devices to continue."))); continue
                    }
                    authorized = hello.serverIdentity == identity
                    log(authorized ? "authorized" : "another server")
                    if authorized { link.enqueue(state(0)) }
                case .control(let command):
                    log("control \(command.name.rawValue) seconds=\(command.seconds.map { "\($0)" } ?? "-") track=\(command.trackId.map { "\($0)" } ?? "-") value=\(command.value ?? "-") session=\(command.sessionId ?? "-")")
                    let known = authorized && session != nil && (command.sessionId == nil || command.sessionId == session)
                    if known {
                        switch command.name {
                        case .play: playing = true
                        case .pause: playing = false
                        case .playPause: playing.toggle()
                        case .seek: time = command.seconds ?? time
                        case .selectAudioTrack: audio = command.trackId ?? audio
                        case .selectSubtitleTrack: subtitle = command.trackId
                        case .stop: session = nil
                        default: break
                        }
                    }
                    if let id = command.commandId { link.enqueue(.commandReceipt(SiloControlCommandReceipt(commandId: id, accepted: known, code: known ? nil : "command_failed"))) }
                    revision += 1; link.enqueue(state(revision))
                case .pong: missed = 0
                case .ping: link.enqueue(.pong)
                case .close(let reason): log("close \(reason ?? "-")")
                case .unsupported(let type): log("unknown message \(type)")
                default: log("other message")
                }
            }
            log("ended")
        } catch { log("ended: \(error)") }
        beat.cancel()
    }
}

let parameters = SiloControlSession.tlsParameters()
parameters.includePeerToPeer = false
parameters.requiredInterfaceType = .loopback
parameters.allowLocalEndpointReuse = true
let listener = try NWListener(using: parameters, on: port)
listener.newConnectionHandler = { connection in Task { @MainActor in await Receiver().serve(connection) } }
listener.stateUpdateHandler = { if case .ready = $0 { log("ready") } else if case .failed(let error) = $0 { log("failed: \(error)"); exit(1) } }
listener.start(queue: .main)
dispatchMain()
