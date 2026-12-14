import Foundation
import Observation

/// What the computer says of its connections (`inf:integrations:list`), as far as Google's row reads it.
public struct PhoneIntegrations: Decodable, Sendable, Equatable {
    /// What the computer says of the person's own client for a row whose sign-in runs as it (`IntegrationClientView`).
    /// A computer from before INF-6342 sends none, and its sign-in needs no setup.
    public struct Client: Decodable, Sendable, Equatable {
        /// Google refused the sign-in's calls to its MCP servers, though the sign-in stands: the client is not marked
        /// for an AI-powered agent (`agent`), or the MCP services of `off` are off (`service`). `link` is the Google
        /// Cloud page that fixes it. A computer from before Drive names Gmail and Calendar in `services` alone.
        public struct Mcp: Decodable, Sendable, Equatable {
            public let refused: String
            public let services: [String]?
            public let off: [String]?
            public let link: String
            public init(refused: String, services: [String]? = nil, off: [String]? = nil, link: String) {
                self.refused = refused; self.services = services; self.off = off; self.link = link
            }
        }
        public let kept: Bool
        public let refused: String?
        public let runClient: Bool?
        /// When Google ends the sign-in, in milliseconds on the computer's clock.
        public let endsAt: Double?
        /// A computer from before the move to Google's MCP servers sends none.
        public let mcp: Mcp?
        /// The sign-in left out Drive, Docs and Sheets; Gmail and Calendar still work.
        public let withoutDrive: Bool?
        public init(kept: Bool, refused: String? = nil, runClient: Bool? = nil, endsAt: Double? = nil, mcp: Mcp? = nil,
                    withoutDrive: Bool? = nil) {
            self.kept = kept; self.refused = refused; self.runClient = runClient; self.endsAt = endsAt; self.mcp = mcp
            self.withoutDrive = withoutDrive
        }
    }
    public struct Row: Decodable, Sendable, Equatable {
        public let id: String
        public let kind: String
        public let account: String?
        public let health: String
        public let client: Client?
    }
    public struct Addable: Decodable, Sendable, Equatable {
        public let kind: String
        public let client: Client?
    }
    public let integrations: [Row]
    public let addable: [Addable]?
}

/// What the Google row says of its client when that outranks its health, and its one next step: the computer's
/// `googleClientState` (src/renderer/src/settings/GoogleClientSetup.tsx), in the same order.
public struct PhoneGoogleClientState: Equatable, Sendable {
    /// `open` opens the Google Cloud page that marks the client for agents, `turnOn` the one that turns refused services
    /// on; `signInAgain` signs in to grant what the sign-in left out.
    public enum Next: Equatable, Sendable {
        case setUpAgain, open(URL), turnOn(URL), signInAgain
        /// Google Cloud's page for an `open` or `turnOn` step, which reads nothing on the computer.
        public var link: URL? {
            switch self {
            case .open(let url), .turnOn(let url): url
            default: nil
            }
        }
    }
    /// The services Google refused, by name, for the words while it still does and once it stops.
    public struct Off: Equatable, Sendable {
        public let count: Int
        public let services: String
    }
    /// `quiet`: the sign-in works, and the line only offers more.
    public enum Tone: Sendable { case danger, warning, quiet }
    public let words: String
    public let detail: String
    public let tone: Tone
    public let next: Next
    public var off: Off? = nil

    /// Sentences as one line: one ending in a full-width stop, as Chinese and Japanese write it, takes no space after
    /// (the computer's `sentences`).
    static func sentences(_ parts: [String]) -> String {
        parts.filter { !$0.isEmpty }.reduce("") { line, part in
            line.isEmpty ? part : ["。", "！", "？"].contains(line.last.map(String.init) ?? "") ? line + part : line + " " + part
        }
    }

    private static func name(_ service: String) -> String {
        switch service {
        case "gmail": PhoneMessages.integrationsGoogleServiceGmail()
        case "calendar": PhoneMessages.integrationsGoogleServiceCalendar()
        case "drive": PhoneMessages.integrationsGoogleServiceDrive()
        case "docs": PhoneMessages.integrationsGoogleServiceDocs()
        default: PhoneMessages.integrationsGoogleServiceSheets()
        }
    }

    /// `computer` is the computer's name, where the sign-in lives.
    public static func of(_ client: PhoneIntegrations.Client?, health: String?, computer: String) -> PhoneGoogleClientState? {
        guard let client else { return nil }
        if client.refused != nil {
            return .init(words: PhoneMessages.integrationsGoogleStopped(), detail: PhoneMessages.integrationsGoogleStoppedDetail(),
                         tone: .danger, next: .setUpAgain)
        }
        guard let health, health != "needs_reauth" else { return nil }
        if let mcp = client.mcp, let link = URL(string: mcp.link), link.scheme == "https" {
            if mcp.refused == "agent" {
                return .init(words: PhoneMessages.integrationsGoogleAgentRefused(),
                             detail: PhoneMessages.integrationsGoogleAgentRefusedDetail(), tone: .warning, next: .open(link))
            }
            if mcp.refused == "service" {
                let off = mcp.off ?? mcp.services ?? []
                let names = PhoneFormats.list(off.map(name))
                let count = max(off.count, 1)
                // What still works: the rest, less Drive, Docs and Sheets while the sign-in leaves them out.
                let works = ["gmail", "calendar", "drive", "docs", "sheets"].filter { service in
                    !off.contains(service) && !(client.withoutDrive == true && ["drive", "docs", "sheets"].contains(service))
                }
                return .init(
                    words: (1...3).contains(off.count) ? PhoneMessages.integrationsGoogleTurnOn(services: names)
                        : PhoneMessages.integrationsGoogleTurnOnAll(),
                    detail: sentences([
                        works.isEmpty ? "" : PhoneMessages.integrationsGoogleServiceWorks(
                            count: works.count, services: PhoneFormats.list(works.map(name))),
                        PhoneMessages.integrationsGoogleServiceOffDetail(count: count, services: names),
                        PhoneMessages.integrationsGoogleTurnOnSteps(),
                    ]),
                    tone: .warning, next: .turnOn(link), off: Off(count: count, services: names))
            }
        }
        if let endsAt = client.endsAt {
            let date = Date(timeIntervalSince1970: endsAt / 1000).formatted(date: .abbreviated, time: .omitted)
            return .init(words: PhoneMessages.integrationsGoogleStops(date: date),
                         detail: PhoneMessages.integrationsGoogleStopsDetail(date: date), tone: .warning, next: .setUpAgain)
        }
        if client.withoutDrive == true {
            return .init(words: PhoneMessages.integrationsGoogleWithoutDrive(),
                         detail: PhoneMessages.phoneGoogleWithoutDriveDetail(computer: computer), tone: .quiet, next: .signInAgain)
        }
        return nil
    }

    public var nextWords: String {
        switch next {
        case .setUpAgain: PhoneMessages.integrationsGoogleSetUpAgain()
        case .open: PhoneMessages.integrationsGoogleOpenCloud()
        case .turnOn: PhoneMessages.integrationsGoogleTurnOnCloud()
        case .signInAgain: PhoneMessages.phoneGoogleSignInAgain()
        }
    }
}

private struct PhoneSignedIn: Decodable, Sendable { let id: String; let view: PhoneIntegrations }

/// Google's row in the phone's Settings (INF-3454's phone part; docs/ios.md, "Google in Settings"). The sign-in runs
/// on the computer, which keeps Google's keys; this phone shows its page, catches the browser's return on its own
/// loopback address and passes it to the computer, or passes the address the person pastes when it cannot listen.
@MainActor @Observable public final class PhoneGoogle {
    public enum Stage: Equatable {
        case idle
        /// Google's notice is up; nothing is asked of the computer until it is accepted.
        case notice
        /// The setup of the person's own client is up: Google's page, then its client file for the computer to keep.
        case setup
        /// The computer's sign-in waits. `page` is its page once heard; `caught` says this phone listens for the
        /// return, and false asks for the address instead.
        case waiting(page: PhoneSignInPage?, caught: Bool)
    }

    /// Google's connection on the computer, or nil when it has none.
    public private(set) var row: PhoneIntegrations.Row?
    /// The computer's facts on the person's own Google client, from its row or, with none, its addable entry.
    public private(set) var client: PhoneIntegrations.Client?
    /// Why the computer refused the client file, under the setup's field.
    public private(set) var setupProblem: String?
    /// The computer answered its connections: the row shows only then.
    public private(set) var read = false
    public private(set) var stage: Stage = .idle
    public private(set) var problem: String?
    /// The pasted address's refusal, under its field.
    public private(set) var refused: String?
    public private(set) var busy = false
    /// The page to show now; the app shows it in a browser inside the app and clears it when that browser closes.
    public var showing: URL?
    /// The row's Google Cloud step was pressed: the app's return asks the computer to check Google again.
    public private(set) var returning = false
    /// The return check runs on the computer.
    public private(set) var checking = false
    /// When the return check began: the computer keeps checking for `followUpWindow` after it.
    public private(set) var checkedAt: Date?
    /// Said once when Google stops refusing after a return check.
    public private(set) var cleared: String?

    @ObservationIgnored private let session: ReadOnlySession
    @ObservationIgnored private var listener: PhoneSignInReturnListener?
    @ObservationIgnored private var asking = 0
    @ObservationIgnored private var cancelling = false
    /// The refusal as it stood at the press: the computer's follow-ups clear services one at a time, and the words
    /// name every one that came back on.
    @ObservationIgnored private var pressedOn: PhoneGoogleClientState?
    @ObservationIgnored private var following: Task<Void, Never>?

    public init(session: ReadOnlySession) {
        self.session = session
        session.onSignInPage = { [weak self] page in self?.heard(page) }
        session.onSignInEnded = { [weak self] id in self?.ended(id) }
    }

    /// The computer takes a sign-in's return from this phone; an older one is named instead of the Sign in button.
    public var homeTakesReturn: Bool { session.homeTakesSignInReturn }

    /// Reads the computer's connections again. One that refuses the read hides the row.
    public func refresh() async {
        do {
            let view = try await session.request(.integrations, as: PhoneIntegrations.self)
            take(view); read = true
            if checkedAt != nil { noteCleared() }
        } catch {
            if case PhoneError.unavailable = error { return }
            read = false
        }
    }

    /// Google signs in only as the person's own client: with none kept, or one Google refused, a sign-in is its setup.
    public var needsSetup: Bool {
        guard let client else { return false }
        return (!client.kept && client.runClient != true) || client.refused != nil
    }

    /// The row's client state, when it outranks the row's health.
    public var clientState: PhoneGoogleClientState? {
        PhoneGoogleClientState.of(client, health: row?.health, computer: session.mac.name)
    }

    /// The row's Google Cloud step was pressed: the next return to the app checks again.
    /// A phone that only reads cannot ask its computer to check, so nothing is armed and its row stays as it is.
    public func pressedGoogleCloud() {
        guard session.canChange else { return }
        returning = true; cleared = nil; pressedOn = clientState
    }

    /// Back from Google Cloud: the computer asks Google again (`inf:integrations:check`), and keeps asking for a few
    /// minutes after (docs/integrations.md, "Google").
    public func returned(now: Date = Date()) async {
        guard returning, let row else { return }
        returning = false
        checking = true; checkedAt = now; defer { checking = false }
        do {
            let view = try await session.request(.integrationCheck, args: [row.id], as: PhoneIntegrations.self)
            take(view)
        } catch { problem = error.localizedDescription }
        noteCleared()
        if pressedOn != nil { follow(from: now) }
    }

    /// Nothing tells the phone when the computer's follow-ups clear a refusal, so it reads the connections again on
    /// the same schedule, a moment after each follow-up (which waits for Google's answer first), and its waiting line
    /// goes when the schedule ends.
    private func follow(from start: Date) {
        following?.cancel()
        following = Task { [weak self] in
            for wait in PhoneGoogleWords.followUpWaits {
                try? await Task.sleep(for: .seconds(wait + 2))
                guard !Task.isCancelled, let google = self, google.checkedAt == start else { return }
                await google.refresh()
            }
            guard !Task.isCancelled, let google = self, google.checkedAt == start else { return }
            google.checkedAt = nil
        }
    }

    /// The line under the row while Google still refuses services inside the computer's follow-up window.
    public func waitingDetail(now: Date = Date()) -> String? {
        guard let checkedAt, now.timeIntervalSince(checkedAt) < Self.followUpWindow,
              let off = clientState?.off else { return nil }
        return PhoneMessages.integrationsGoogleNotOnYet(count: off.count)
    }

    /// How long the computer keeps checking after a check that finds a refusal.
    public static let followUpWindow: TimeInterval = PhoneGoogleWords.followUpWaits.reduce(0, +)

    private func noteCleared() {
        guard let pressedOn, pressedOn.next.link != nil, clientState?.next.link == nil else { return }
        cleared = pressedOn.off.map { PhoneMessages.integrationsGoogleServicesOn(count: $0.count, services: $0.services) }
            ?? PhoneMessages.integrationsGoogleAgentOn()
        checkedAt = nil
        self.pressedOn = nil
    }

    /// Sign in: shows Google's notice first, which must be accepted before anything is asked of the computer; with no
    /// client of the person's kept, the setup comes first.
    public func begin() {
        problem = nil; refused = nil; setupProblem = nil
        stage = needsSetup ? .setup : .notice
    }

    /// Set up (again): the setup, whatever is kept now.
    public func beginSetup() { problem = nil; refused = nil; setupProblem = nil; stage = .setup }

    public func declineNotice() { if stage == .notice { stage = .idle } }

    public func declineSetup() { if stage == .setup { stage = .idle } }

    /// Hands the client file to the computer, which keeps its secret in Secrets and answers its connections; kept, the
    /// sign-in goes on to Google's notice, as on the computer.
    public func keepClient(_ file: String) async {
        guard stage == .setup, !file.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else { return }
        busy = true; setupProblem = nil; defer { busy = false }
        do {
            let view = try await session.request(.keepClient, args: [PhoneGoogleWords.kind, file], as: PhoneIntegrations.self)
            take(view)
            if stage == .setup { stage = .notice }
        } catch { setupProblem = error.localizedDescription }
    }

    /// The notice was accepted: the computer starts its sign-in and answers once the browser came back.
    public func accept() {
        guard stage == .notice else { return }
        problem = nil; refused = nil; cancelling = false
        stage = .waiting(page: nil, caught: false)
        asking += 1
        let current = asking
        Task {
            do {
                let answer = try await session.request(.signIn, args: [PhoneGoogleWords.kind, ["noticeAccepted": true]],
                                                       as: PhoneSignedIn.self, waits: false)
                take(answer.view)
                if current == asking { finish() }
            } catch {
                guard current == asking else { return }
                switch error {
                // Out of reach or unconfirmed: the sign-in still waits there, and its end says when it stopped.
                case PhoneError.unavailable, PhoneError.unconfirmed: return
                default:
                    if !cancelling { problem = error.localizedDescription }
                    finish()
                }
            }
        }
    }

    public func openAgain() { if case .waiting(let page?, _) = stage { showing = page.url } }

    public func cancel() async {
        cancelling = true
        busy = true; defer { busy = false }
        do {
            let view = try await session.request(.signInCancel, as: PhoneIntegrations.self)
            take(view)
        } catch { problem = error.localizedDescription }
        finish()
    }

    /// Hands the address the browser ended on to the computer, which passes it to its waiting sign-in once.
    public func paste(_ address: String) async {
        guard case .waiting(let page?, _) = stage else { return }
        let said = address.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !said.isEmpty else { return }
        busy = true; refused = nil; defer { busy = false }
        do {
            let answer = try await session.request(.signInReturn, args: [["id": page.id, "address": said]], as: PhoneSignInAnswer.self)
            if answer.status != 200 { refused = PhoneGoogleWords.pasteRefused }
        } catch { refused = error.localizedDescription }
    }

    /// Signs out: the computer forgets Google's sign-in and removes the connection.
    public func signOut() async {
        guard let row else { return }
        busy = true; problem = nil; defer { busy = false }
        do {
            let view = try await session.request(.integrationRemove, args: [row.id], as: PhoneIntegrations.self)
            take(view)
        } catch { problem = error.localizedDescription }
    }

    /// The computer's sign-in opened its page for its views. Only a sign-in this phone asked for shows it here.
    private func heard(_ page: PhoneSignInPage) {
        guard case .waiting(nil, _) = stage else { return }
        stage = .waiting(page: page, caught: false)
        Task {
            let session = session
            let started = await PhoneSignInReturnListener.start(port: page.port) { [weak self] path in
                let answer = await Self.handBack(session, id: page.id, address: path)
                if answer.status == 502 { await self?.lost(page.id) }
                return answer
            }
            guard case .waiting(let now?, _) = stage, now.id == page.id else { started?.stop(); return }
            listener = started
            stage = .waiting(page: page, caught: started != nil)
            if !Self.isolated { showing = page.url }
        }
    }

    /// Passes the browser's return to the computer and answers the page it said; one it cannot pass says why.
    nonisolated private static func handBack(_ session: ReadOnlySession, id: String, address: String) async -> PhoneSignInAnswer {
        do {
            return try await session.request(.signInReturn, args: [["id": id, "address": address]], as: PhoneSignInAnswer.self)
        } catch {
            return PhoneSignInAnswer(status: 502, page: "<!doctype html><meta charset=utf-8><p>\(error.localizedDescription)</p>")
        }
    }

    /// The return could not reach the computer: the address is asked for instead, as on the computers.
    private func lost(_ id: String) {
        guard case .waiting(let page?, true) = stage, page.id == id else { return }
        stage = .waiting(page: page, caught: false)
    }

    /// The computer's sign-in stopped waiting, whatever ended it.
    private func ended(_ id: String) {
        guard case .waiting(let page?, _) = stage, page.id == id else { return }
        finish()
        Task { await refresh() }
    }

    private func finish() {
        listener?.stop(); listener = nil
        stage = .idle; showing = nil
    }

    private func take(_ view: PhoneIntegrations) {
        row = view.integrations.first { $0.kind == PhoneGoogleWords.kind }
        client = row?.client ?? view.addable?.first { $0.kind == PhoneGoogleWords.kind }?.client
        read = true
    }

    /// The isolated phone check never opens a browser: the simulator shares its computer's loopback address, so a
    /// browser there would reach the computer's own sign-in directly, which no phone does.
    private static var isolated: Bool { ProcessInfo.processInfo.environment["INFINITARY_ISOLATED_PHONE_TEST"] == "1" }
}
