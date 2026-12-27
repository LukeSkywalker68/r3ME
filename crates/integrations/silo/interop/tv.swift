// A stand-in for the Silo app on an Apple TV, for scripts/silo-remote-interop.sh: it speaks through Silo's own message
// types, framing and encryption settings, decides by Silo's own rules who may start a title, all of which the script
// compiles in from silo-apple, and answers as that app's receiver does (TVControlReceiver.swift). It listens on this Mac
// alone and announces itself to nobody.
// Usage: tv <port> <server identity> <the profile its viewer is on>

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
enum ServerRegistry { // as in Networking/ServerRegistry.swift, less what makes two spellings of one address alike
    static func normalize(url: String) -> String {
        var s = url.trimmingCharacters(in: .whitespacesAndNewlines)
        while s.hasSuffix("/") { s.removeLast() }
        return s
    }
    static func serverId(for url: String) -> String {
        Data(normalize(url: url).utf8).base64EncodedString().replacingOccurrences(of: "+", with: "-").replacingOccurrences(of: "/", with: "_").replacingOccurrences(of: "=", with: "")
    }
    static func serversMatch(serverId a: String?, verifiedServerId x: String?, serverId b: String?, verifiedServerId y: String?) -> Bool {
        if let a, let b, !a.isEmpty, a == b { return true }
        guard let x, let y, !x.isEmpty else { return false }
        return x == y
    }
}

let port = NWEndpoint.Port(rawValue: UInt16(CommandLine.arguments[1])!)!
let identity = CommandLine.arguments[2]
let ownProfile = CommandLine.arguments[3]
let ownServer = ServerRegistry.serverId(for: "http://another-address:8080")
func log(_ text: String) { print(text); fflush(stdout) }

/// The profile the TV has on loan, which outlives the connection it came by.
struct Loan {
    @MainActor static var now: Loan?
    let generation = UUID()
    let offer: SiloControlHandoffOffer
    let device: String
    let connection: UUID
    let token: String
}

@MainActor
final class Receiver {
    var playing = true, time = 100.0, audio: Int64 = 1, subtitle: Int64?, session: String? = "session-1"
    var content = "film-1", loading = false
    let connection = UUID()
    var asked: SiloControlHandoffOffer?, ready: UUID?, own: SiloControlReceiverPolicy.OwnIdentityApproval?, device = "", takesTokens = false
    var controllers: [ObjectIdentifier: SiloControlSession] = [:]

    func state(_ revision: Int64) -> SiloControlMessage {
        let track = { (kind: String, id: Int64, title: String) in SiloControlTrack(kind: kind, trackId: id, title: title, detail: nil) }
        return .state(SiloControlPlaybackState(
            contentId: session == nil && !loading ? nil : content, sessionId: session, title: session == nil ? "Ready" : "Arrival", subtitle: nil,
            isPlaying: playing && session != nil, isLoading: loading, isBuffering: false, currentTime: time, duration: 6960,
            audioTracks: [track("audio", 1, "English"), track("audio", 2, "Dutch")], subtitleTracks: [track("subtitle", 7, "English"), track("subtitle", 9, "Dutch")],
            selectedAudioTrackId: audio, selectedSubtitleTrackId: subtitle, qualityOptions: [], activeQualityId: "auto", isQualitySwitching: false,
            playbackSpeed: 1, videoGravity: "fit", hdrEnabled: true, supportsVideoGravity: true, volume: 1, isMuted: false,
            hasNextEpisode: false, nextEpisodeTitle: nil, error: nil,
            contextActions: [SiloControlContextAction(id: "intro-1", name: "skip_intro", remainingSeconds: nil)], revision: revision))
    }

    /// What the TV answers an offer with: `beginHandoff` in TVControlReceiver.swift.
    func offered(_ offer: SiloControlHandoffOffer, authorized: Bool) -> SiloControlMessage {
        guard offer.serverIdMatchesURL else {
            return .handoffCancel(SiloControlHandoffCancel(requestId: offer.requestId, reason: "handoff_failed", message: "The phone's server identity does not match its URL."))
        }
        (ready, own) = (nil, nil)
        if SiloControlReceiverPolicy.canUseOwnIdentity(authorizedAtHello: authorized, holdsTemporaryIdentity: Loan.now != nil, signedIn: true, ownServerId: ownServer, ownServerIdentity: identity,
                                                       ownProfileId: ownProfile, offerServerId: offer.serverId, offerServerIdentity: offer.serverIdentity, offerProfileId: offer.profileId) {
            own = .init(serverId: offer.serverId, serverIdentity: offer.serverIdentity, profileId: offer.profileId)
            return answer(offer, token: nil, reused: true)
        }
        if let loan = Loan.now, SiloControlReceiverPolicy.mayReuseIdentity(offerMatchesIdentity: loan.offer.profileId == offer.profileId && loan.offer.serverId == offer.serverId && loan.device == device,
                                                                           identityConnection: loan.connection, connection: connection, issuedResumeToken: loan.token, offeredResumeToken: offer.resumeToken) {
            ready = loan.generation
            return answer(offer, token: loan.token, reused: true)
        }
        asked = offer
        return .handoffChallenge(SiloControlHandoffChallenge(requestId: offer.requestId, userCode: "4821-7730", matchCode: "warm pony", expiresAt: "2030-01-01T00:00:00Z"))
    }

    func answer(_ offer: SiloControlHandoffOffer, token: String?, reused: Bool) -> SiloControlMessage {
        .handoffReady(SiloControlHandoffReady(requestId: offer.requestId, serverId: offer.serverId, profileId: offer.profileId, sessionExpiresAt: "2030-01-01T00:00:00Z", reused: reused, resumeToken: takesTokens ? token : nil))
    }

    /// Why a title is not started, or nothing.
    func launched(_ launch: SiloControlLaunchRequest) -> SiloControlMessage? {
        guard SiloControlReceiverPolicy.canLaunch(readyGeneration: ready, activeGeneration: Loan.now?.generation, ownIdentityApproval: own, currentOwnServerId: ownServer,
                                                  currentOwnServerIdentity: identity, currentOwnProfileId: ownProfile) else {
            return .error(SiloControlErrorMessage(code: "handoff_required", message: "Prepare the phone profile before playing."))
        }
        (ready, own) = (nil, nil)
        (content, session, loading, time) = (launch.playback.contentId, nil, true, launch.playback.resumePosition ?? 1800)
        Task { @MainActor in
            try? await Task.sleep(for: .milliseconds(700))
            (session, loading, playing) = ("session-\(content)", false, true)
        }
        return nil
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
                    (device, takesTokens) = (hello.deviceId, hello.features?.contains(SiloControlFeature.resumeToken) == true)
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
                case .handoffOffer(let offer):
                    let reply = offered(offer, authorized: authorized)
                    if case .handoffChallenge = reply { log("offer of \(offer.profileId) for \(offer.title ?? "-"): asks the server") } else { log("offer of \(offer.profileId) for \(offer.title ?? "-"): answered at once") }
                    link.enqueue(reply)
                case .handoffApproved(let approved):
                    guard let offer = asked, offer.requestId == approved.requestId else { log("approved something else"); continue }
                    let loan = Loan(offer: offer, device: device, connection: self.connection, token: SiloControlReceiverPolicy.makeResumeToken())
                    (Loan.now, asked, ready) = (loan, nil, loan.generation)
                    link.enqueue(answer(offer, token: loan.token, reused: false))
                case .handoffCancel(let cancel): log("cancel \(cancel.reason)"); asked = nil
                case .launch(let launch):
                    let refusal = launched(launch)
                    log("launch \(launch.playback.contentId) fromBeginning=\(launch.playback.startFromBeginning): \(refusal == nil ? "taken" : "refused")")
                    if let refusal { link.enqueue(refusal) }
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
