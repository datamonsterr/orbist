import Foundation
import Testing
@testable import InfinitaryKit

private final class DispatchRaceStore: PhoneOutboxBackingStore, @unchecked Sendable {
    private let condition = NSCondition()
    private var storedData: Data?
    private var trigger: (@Sendable (Data) -> Bool)?
    private var holding = false
    private var released = true

    func load() throws -> Data? {
        condition.lock()
        defer { condition.unlock() }
        return storedData
    }

    func save(_ data: Data) throws {
        condition.lock()
        defer { condition.unlock() }
        if let trigger, trigger(data) {
            self.trigger = nil
            holding = true
            let backstop = Date().addingTimeInterval(30)
            while !released, condition.wait(until: backstop) {}
            holding = false
        }
        storedData = data
    }

    func erase() throws {
        condition.lock()
        defer { condition.unlock() }
        storedData = nil
    }

    func hold(when trigger: @escaping @Sendable (Data) -> Bool) {
        condition.lock()
        defer { condition.unlock() }
        self.trigger = trigger
        released = false
    }

    var isHolding: Bool {
        condition.lock()
        defer { condition.unlock() }
        return holding
    }

    func release() {
        condition.lock()
        defer { condition.unlock() }
        trigger = nil
        released = true
        condition.broadcast()
    }

    static func uncertainSave(askID: String, sinceMs: Int64? = nil) -> @Sendable (Data) -> Bool {
        { data in
            guard let root = try? JSONSerialization.jsonObject(with: data) as? [String: Any],
                  let pending = root["pending"] as? [[String: Any]],
                  let entry = pending.first(where: { $0["id"] as? String == askID }),
                  let status = entry["status"] as? [String: Any],
                  status["uncertain"] != nil
            else { return false }
            guard let sinceMs else { return true }
            return (entry["uncertainSinceMs"] as? Int).map(Int64.init) == sinceMs
        }
    }
}

private struct DispatchRaceSend: Equatable, Sendable {
    let transport: String
    let key: String
}

private struct DispatchRaceTransportLost: Error {}

@MainActor
private final class DispatchRaceLedger {
    var sends: [DispatchRaceSend] = []
    var transports: [String] { sends.map(\.transport) }
}

@MainActor
private final class DispatchRaceTransport {
    enum Reply { case accept, dropConnection }

    let label: String
    let pairingID: String
    let ledger: DispatchRaceLedger
    var reply: Reply = .accept

    init(label: String, pairingID: String, ledger: DispatchRaceLedger) {
        self.label = label
        self.pairingID = pairingID
        self.ledger = ledger
    }

    var token: ObjectIdentifier { ObjectIdentifier(self) }

    func bind(_ coordinator: PhoneOutboxSessionCoordinator) {
        let pairingID = pairingID
        coordinator.bindTransport(
            token: token,
            inReach: { true },
            boardFresh: { true },
            pairingID: { pairingID },
            hasBoard: { true },
            sendAsk: { [weak self] _, _, key in
                guard let self else { throw DispatchRaceTransportLost() }
                self.ledger.sends.append(DispatchRaceSend(transport: self.label, key: key))
                switch self.reply {
                case .accept:
                    return PhoneAnswer(ok: true, text: nil)
                case .dropConnection:
                    throw DispatchRaceTransportLost()
                }
            }
        )
    }
}

private enum DispatchRaceInterruption: String, CaseIterable, Sendable {
    case disconnect
    case unbind
    case disconnectThenSameTransportReconnects
    case unbindThenReplacementBinds
    case replacementBindsDirectly
    case replacementWithDifferentPairing

    var keepsPairing: Bool { self != .replacementWithDifferentPairing }

    var reconnectedTransport: String? {
        switch self {
        case .disconnect, .unbind: nil
        case .disconnectThenSameTransportReconnects: "original"
        case .unbindThenReplacementBinds, .replacementBindsDirectly: "replacement"
        case .replacementWithDifferentPairing: "foreign"
        }
    }
}

@MainActor
private final class DispatchRaceRig {
    static let identity = PhoneOutboxIdentity(hostPin: "race-host", phonePin: "race-phone")!
    static let pairing = "race-pairing-1"
    static let otherPairing = "race-pairing-2"
    static let projectID = "race/project"

    let store = DispatchRaceStore()
    let ledger = DispatchRaceLedger()
    let outbox: PhoneOutbox
    let coordinator: PhoneOutboxSessionCoordinator
    let original: DispatchRaceTransport
    let replacement: DispatchRaceTransport
    let foreign: DispatchRaceTransport

    init() {
        outbox = PhoneOutbox(store: store)
        coordinator = PhoneOutboxSessionCoordinator(identity: Self.identity, outbox: outbox)
        original = DispatchRaceTransport(label: "original", pairingID: Self.pairing, ledger: ledger)
        replacement = DispatchRaceTransport(label: "replacement", pairingID: Self.pairing, ledger: ledger)
        foreign = DispatchRaceTransport(label: "foreign", pairingID: Self.otherPairing, ledger: ledger)
    }

    static func grant(pairingID: String = pairing, contactAtMs: Int64, extraProject: Bool = false) -> PhoneOutboxGrant {
        var projects = [PhoneOutboxProject(id: projectID, key: "RACE", name: "Race")!]
        if extraProject {
            projects.append(PhoneOutboxProject(id: "race/extra", key: "EXTRA", name: "Extra")!)
        }
        return PhoneOutboxGrant(
            identity: identity,
            pairingID: pairingID,
            fullAccess: true,
            capabilities: [PhoneOutboxGrant.workspaceCapability, PhoneOutboxGrant.keyedAsksCapability],
            projects: projects,
            contactAtMs: contactAtMs
        )
    }

    func queueAsk() async throws -> PhoneOutboxAsk {
        await coordinator.restore()
        original.bind(coordinator)
        await coordinator.handleVerifiedGrant(Self.grant(contactAtMs: 1_000), boardFresh: false, sessionToken: original.token)
        try #require(coordinator.canQueueOffline, "setup grant did not enable the offline queue")
        return try await coordinator.enqueue(text: "held ask", scope: .project(id: Self.projectID), nowMs: 1_100)
    }

    func makeUncertain(_ ask: PhoneOutboxAsk) async throws {
        original.reply = .dropConnection
        await coordinator.handleVerifiedGrant(Self.grant(contactAtMs: 2_000), boardFresh: true, sessionToken: original.token)
        let settled = await waitUntil { [self] in
            guard ledger.sends.count == 1, !coordinator.isDraining else { return false }
            guard let snapshot = try? await outbox.snapshot() else { return false }
            return !snapshot.hasActiveDispatch
        }
        try #require(settled, "setup drain did not leave the ask uncertain")
        let status = try await outbox.snapshot().pending.first(where: { $0.id == ask.id })?.status
        try #require(status == .uncertain, "setup ask is not uncertain")
        ledger.sends.removeAll()
        original.reply = .accept
    }

    func interrupt(_ interruption: DispatchRaceInterruption) -> Task<Void, Never>? {
        let coordinator = coordinator
        switch interruption {
        case .disconnect:
            coordinator.handleDisconnected(sessionToken: original.token)
            return nil
        case .unbind:
            coordinator.unbind()
            return nil
        case .disconnectThenSameTransportReconnects:
            coordinator.handleDisconnected(sessionToken: original.token)
            return reconnect(original, pairingID: Self.pairing)
        case .unbindThenReplacementBinds:
            coordinator.unbind()
            replacement.bind(coordinator)
            return reconnect(replacement, pairingID: Self.pairing)
        case .replacementBindsDirectly:
            replacement.bind(coordinator)
            return reconnect(replacement, pairingID: Self.pairing)
        case .replacementWithDifferentPairing:
            foreign.bind(coordinator)
            return reconnect(foreign, pairingID: Self.otherPairing)
        }
    }

    private func reconnect(_ transport: DispatchRaceTransport, pairingID: String) -> Task<Void, Never> {
        let coordinator = coordinator
        let token = transport.token
        let grant = Self.grant(pairingID: pairingID, contactAtMs: 3_000, extraProject: true)
        return Task { @MainActor in
            await coordinator.handleVerifiedGrant(grant, boardFresh: true, sessionToken: token)
        }
    }

    func settle() async {
        for _ in 0..<64 {
            _ = try? await outbox.snapshot()
            await Task.yield()
        }
    }

    func waitUntil(_ condition: @MainActor () async -> Bool) async -> Bool {
        let clock = ContinuousClock()
        let deadline = clock.now.advanced(by: .seconds(5))
        while clock.now < deadline, !Task.isCancelled {
            if await condition() { return true }
            try? await Task.sleep(for: .milliseconds(1))
        }
        return await condition()
    }

    func status(of ask: PhoneOutboxAsk) async throws -> PhoneOutboxAskStatus? {
        try await outbox.snapshot().pending.first(where: { $0.id == ask.id })?.status
    }
}

@Suite(.serialized, .timeLimit(.minutes(1)))
@MainActor
struct PhoneOutboxDispatchRaceTests {
    @Test func heldDrainSaveStillSendsOnStableGrant() async throws {
        let rig = DispatchRaceRig()
        defer { rig.store.release() }
        let ask = try await rig.queueAsk()

        rig.store.hold(when: DispatchRaceStore.uncertainSave(askID: ask.id))
        await rig.coordinator.handleVerifiedGrant(DispatchRaceRig.grant(contactAtMs: 2_000), boardFresh: true, sessionToken: rig.original.token)
        let held = await rig.waitUntil { rig.store.isHolding }
        try #require(held, "drain never reached the durable uncertain save")
        #expect(rig.ledger.sends.isEmpty)

        let reverify = Task { @MainActor in
            await rig.coordinator.handleVerifiedGrant(DispatchRaceRig.grant(contactAtMs: 2_000), boardFresh: true, sessionToken: rig.original.token)
        }
        rig.store.release()
        await reverify.value

        let delivered = await rig.waitUntil {
            rig.ledger.sends.count == 1 && rig.coordinator.pending.isEmpty && !rig.coordinator.isDraining
        }
        await rig.settle()
        #expect(delivered, "stable grant did not deliver the held ask")
        #expect(rig.ledger.transports == ["original"])
        #expect(rig.ledger.sends.first?.key == ask.id)
        let settledState = try await rig.outbox.snapshot()
        #expect(settledState.pending.isEmpty)
        #expect(settledState.hasActiveDispatch == false)
    }

    @Test(arguments: DispatchRaceInterruption.allCases)
    fileprivate func heldDrainSaveNeverForwardsAfterSessionChange(_ interruption: DispatchRaceInterruption) async throws {
        let rig = DispatchRaceRig()
        defer { rig.store.release() }
        let ask = try await rig.queueAsk()

        rig.store.hold(when: DispatchRaceStore.uncertainSave(askID: ask.id))
        await rig.coordinator.handleVerifiedGrant(DispatchRaceRig.grant(contactAtMs: 2_000), boardFresh: true, sessionToken: rig.original.token)
        let held = await rig.waitUntil { rig.store.isHolding }
        try #require(held, "drain never reached the durable uncertain save")

        let reconnect = rig.interrupt(interruption)
        rig.store.release()
        await reconnect?.value

        let quiet = await rig.waitUntil {
            if !rig.ledger.sends.isEmpty { return true }
            guard let snapshot = try? await rig.outbox.snapshot() else { return false }
            return !snapshot.hasActiveDispatch
        }
        await rig.settle()

        #expect(rig.ledger.transports.isEmpty, "the held ask was forwarded after its session changed")
        #expect(quiet, "the interrupted dispatch lease was never released")
        let interrupted = try await rig.outbox.snapshot()
        #expect(interrupted.hasActiveDispatch == false)
        guard rig.ledger.sends.isEmpty else { return }

        let status = try await rig.status(of: ask)
        if interruption.keepsPairing {
            #expect(status == .uncertain)
        } else {
            #expect(status == .refused(.homeChanged))
        }

        guard interruption.keepsPairing, let target = interruption.reconnectedTransport else { return }
        try await rig.coordinator.retryUncertain(askID: ask.id, nowMs: 9_000)
        #expect(rig.ledger.transports == [target])
        #expect(rig.ledger.sends.first?.key == ask.id)
        let retried = try await rig.outbox.snapshot()
        #expect(retried.pending.isEmpty)
    }

    @Test func heldRetrySaveStillSendsOnStableGrant() async throws {
        let rig = DispatchRaceRig()
        defer { rig.store.release() }
        let ask = try await rig.queueAsk()
        try await rig.makeUncertain(ask)

        rig.store.hold(when: DispatchRaceStore.uncertainSave(askID: ask.id, sinceMs: 4_242))
        let coordinator = rig.coordinator
        let retry = Task { @MainActor in
            try await coordinator.retryUncertain(askID: ask.id, nowMs: 4_242)
        }
        let held = await rig.waitUntil { rig.store.isHolding }
        try #require(held, "retry never reached its durable save")
        #expect(rig.ledger.sends.isEmpty)

        rig.store.release()
        try await retry.value

        #expect(rig.ledger.transports == ["original"])
        #expect(rig.ledger.sends.first?.key == ask.id)
        let settledState = try await rig.outbox.snapshot()
        #expect(settledState.pending.isEmpty)
        #expect(settledState.hasActiveDispatch == false)
    }

    @Test(arguments: DispatchRaceInterruption.allCases)
    fileprivate func heldRetrySaveNeverForwardsAfterSessionChange(_ interruption: DispatchRaceInterruption) async throws {
        let rig = DispatchRaceRig()
        defer { rig.store.release() }
        let ask = try await rig.queueAsk()
        try await rig.makeUncertain(ask)

        rig.store.hold(when: DispatchRaceStore.uncertainSave(askID: ask.id, sinceMs: 4_242))
        let coordinator = rig.coordinator
        let retry = Task { @MainActor in
            try await coordinator.retryUncertain(askID: ask.id, nowMs: 4_242)
        }
        let held = await rig.waitUntil { rig.store.isHolding }
        try #require(held, "retry never reached its durable save")

        let reconnect = rig.interrupt(interruption)
        rig.store.release()
        let outcome = await retry.result
        await reconnect?.value
        await rig.settle()

        if case .success = outcome {
            Issue.record("retry reported success after its session changed")
        }
        #expect(rig.ledger.transports.isEmpty, "the retried ask was forwarded after its session changed")
        let interrupted = try await rig.outbox.snapshot()
        #expect(interrupted.hasActiveDispatch == false, "the interrupted retry lease was never released")
        guard rig.ledger.sends.isEmpty else { return }

        let status = try await rig.status(of: ask)
        if interruption.keepsPairing {
            #expect(status == .uncertain)
        } else {
            #expect(status == .refused(.homeChanged))
        }

        guard interruption.keepsPairing, let target = interruption.reconnectedTransport else { return }
        try await rig.coordinator.retryUncertain(askID: ask.id, nowMs: 9_000)
        #expect(rig.ledger.transports == [target])
        #expect(rig.ledger.sends.first?.key == ask.id)
        let retried = try await rig.outbox.snapshot()
        #expect(retried.pending.isEmpty)
    }
}
