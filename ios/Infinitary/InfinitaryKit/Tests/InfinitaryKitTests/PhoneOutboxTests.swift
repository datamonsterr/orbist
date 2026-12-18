import Foundation
import Testing
@testable import InfinitaryKit

#if canImport(CryptoKit) && canImport(Security)
import CryptoKit
#endif

private final class MemoryOutboxStore: PhoneOutboxBackingStore, @unchecked Sendable {
    private let lock = NSLock()
    var storedData: Data?
    var loadError: Error?
    var saveError: Error?
    var eraseError: Error?
    var saveCount = 0
    var eraseCount = 0

    func load() throws -> Data? {
        try lock.withLock {
            if let loadError { throw loadError }
            return storedData
        }
    }

    func save(_ data: Data) throws {
        try lock.withLock {
            if let saveError { throw saveError }
            storedData = data
            saveCount += 1
        }
    }

    func erase() throws {
        try lock.withLock {
            if let eraseError { throw eraseError }
            storedData = nil
            eraseCount += 1
        }
    }
}

private final class MockOutboxSealer: PhoneOutboxSealer, @unchecked Sendable {
    private let lock = NSLock()
    var hasKey = false
    var createKeyCalls = 0
    var deleteKeyCalls = 0

    func seal(_ plaintext: Data) throws -> Data {
        lock.withLock {
            if !hasKey {
                hasKey = true
                createKeyCalls += 1
            }
            return Data("SEALED:".utf8) + plaintext
        }
    }

    func open(_ ciphertext: Data) throws -> Data {
        try lock.withLock {
            guard hasKey else { throw PhoneOutboxError.storageUnavailable }
            let prefix = Data("SEALED:".utf8)
            guard ciphertext.starts(with: prefix) else {
                throw PhoneOutboxError.storageUnavailable
            }
            return Data(ciphertext.dropFirst(prefix.count))
        }
    }

    func deleteKey() throws {
        lock.withLock {
            hasKey = false
            deleteKeyCalls += 1
        }
    }
}

private enum SimulatedStoreError: Error {
    case locked
    case writeDenied
    case eraseInterrupted
}

struct PhoneOutboxTests {
    private let identityA = PhoneOutboxIdentity(hostPin: "host-pin-alpha", phonePin: "phone-pin-1")!
    private let identityB = PhoneOutboxIdentity(hostPin: "host-pin-beta", phonePin: "phone-pin-1")!
    private let project1 = PhoneOutboxProject(id: "project/1", key: "ORB", name: "Orbist")!
    private let project2 = PhoneOutboxProject(id: "project/2", key: "MON", name: "Moonrise")!

    private func makeGrant(
        identity: PhoneOutboxIdentity? = nil,
        pairingID: String = "pair-1",
        fullAccess: Bool = true,
        capabilities: Set<String> = [PhoneOutboxGrant.workspaceCapability, PhoneOutboxGrant.keyedAsksCapability],
        projects: [PhoneOutboxProject]? = nil,
        contactAtMs: Int64 = 1_000
    ) -> PhoneOutboxGrant {
        PhoneOutboxGrant(
            identity: identity ?? identityA,
            pairingID: pairingID,
            fullAccess: fullAccess,
            capabilities: capabilities,
            projects: projects ?? [project1, project2],
            contactAtMs: contactAtMs
        )
    }

    @Test func lostDeviceWaitsAcrossRestartAndClearsOnlyOnItsReceipt() async throws {
        let store = MemoryOutboxStore()
        let box = PhoneOutbox(store: store)
        _ = try await box.restore()
        _ = try await box.recordVerifiedSession(makeGrant())
        let row = DeviceTrust.Row(id: "7", name: "Tablet", role: nil, device: nil)
        _ = try await box.updateTrust(DeviceTrust(revision: 9, devices: [row], challenges: []), pairing: "pair-1")
        let pending = try await box.queueLoss("7", notify: true)
        let restarted = PhoneOutbox(store: store)
        let recovered = try await restarted.restore()
        #expect(recovered.lost == pending.lost)
        let loss = try #require(recovered.lost)
        #expect(loss.notify)
        let done = try await restarted.deliveredLoss(loss.key)
        #expect(done.lost == nil)
    }

    @Test func enqueueAndRestoreAcrossRestartPreservesFIFOAndImmutableScope() async throws {
        let store = MemoryOutboxStore()
        let outbox1 = PhoneOutbox(store: store)
        _ = try await outbox1.restore()
        _ = try await outbox1.recordVerifiedSession(makeGrant())

        let ask1 = try await outbox1.enqueue(text: "  First ask  \n", scope: .project(id: "project/1"), nowMs: 1_010)
        let ask2 = try await outbox1.enqueue(text: "Second ask", scope: .global, nowMs: 1_020)
        let ask3 = try await outbox1.enqueue(text: "Third ask", scope: .allProjects, nowMs: 1_030)

        #expect(ask1.text == "First ask")
        #expect(ask1.scope == .project(id: "project/1"))
        #expect(ask1.status == .queued)
        #expect(UUID(uuidString: ask1.id) != nil)
        #expect(Set([ask1.id, ask2.id, ask3.id]).count == 3)

        // Simulate app restart with a fresh PhoneOutbox instance reading the same store.
        let outbox2 = PhoneOutbox(store: store)
        let restored = try await outbox2.restore()
        #expect(restored.identity == identityA)
        #expect(restored.pairingID == "pair-1")
        #expect(restored.canQueueOffline)
        #expect(restored.pending.map(\.id) == [ask1.id, ask2.id, ask3.id])
        #expect(restored.pending.map(\.scope) == [.project(id: "project/1"), .global, .allProjects])
    }

    @Test func marksUncertainDurablyBeforeReturningAndFailsClosedOnWriteError() async throws {
        let store = MemoryOutboxStore()
        let outbox = PhoneOutbox(store: store)
        _ = try await outbox.restore()
        let grant = makeGrant()
        _ = try await outbox.recordVerifiedSession(grant)

        let ask = try await outbox.enqueue(text: "Check status", scope: .project(id: "project/1"), nowMs: 2_000)

        // Inject write failure before beginNextSend: must not return dispatch and must leave ask queued.
        store.saveError = SimulatedStoreError.writeDenied
        await #expect(throws: PhoneOutboxError.self) {
            _ = try await outbox.beginNextSend(verified: grant, nowMs: 2_010)
        }
        let afterFail = try await outbox.snapshot()
        #expect(afterFail.pending.first?.status == .queued)
        #expect(!afterFail.hasActiveDispatch)

        // Clear error: beginNextSend marks uncertain durably BEFORE returning dispatch.
        store.saveError = nil
        let dispatch = try await outbox.beginNextSend(verified: grant, nowMs: 2_020)
        #expect(dispatch != nil)
        #expect(dispatch?.askID == ask.id)
        #expect(dispatch?.key == ask.id)
        #expect(dispatch?.text == "Check status")
        #expect(dispatch?.scope == .project(id: "project/1"))

        // Verify persisted state on disk is already .uncertain!
        let restarted = PhoneOutbox(store: store)
        let snap = try await restarted.restore()
        #expect(snap.pending.count == 1)
        #expect(snap.pending[0].status == .uncertain)

        // Restart must NEVER auto-retry uncertain entries on beginNextSend.
        let auto = try await restarted.beginNextSend(verified: grant, nowMs: 2_030)
        #expect(auto == nil)
    }

    @Test func explicitRetryAfterCrashUsesIdenticalKeyScopeAndTextAndPreservesOrder() async throws {
        let store = MemoryOutboxStore()
        let outbox1 = PhoneOutbox(store: store)
        _ = try await outbox1.restore()
        let grant = makeGrant()
        _ = try await outbox1.recordVerifiedSession(grant)

        let ask1 = try await outbox1.enqueue(text: "First", scope: .project(id: "project/1"), nowMs: 3_000)
        let ask2 = try await outbox1.enqueue(text: "Second", scope: .global, nowMs: 3_010)

        let d1 = try await outbox1.beginNextSend(verified: grant, nowMs: 3_020)
        #expect(d1?.askID == ask1.id)
        // Simulate crash before confirmSent (transport lost).
        try await outbox1.markTransportLost(dispatch: d1!)
        #expect(try await outbox1.snapshot().pending[0].status == .uncertain)

        // Restart
        let outbox2 = PhoneOutbox(store: store)
        _ = try await outbox2.restore()

        // Explicit retry of ask1 reuses exact key, scope, and text.
        let retry = try await outbox2.retryUncertain(askID: ask1.id, verified: grant, nowMs: 3_030)
        #expect(retry.askID == ask1.id)
        #expect(retry.key == ask1.id)
        #expect(retry.text == "First")
        #expect(retry.scope == .project(id: "project/1"))

        // One active dispatch at most.
        await #expect(throws: PhoneOutboxError.dispatchInProgress) {
            _ = try await outbox2.beginNextSend(verified: grant, nowMs: 3_035)
        }

        // Confirmed success removes ONLY ask1, leaving ask2 queued.
        try await outbox2.confirmSent(dispatch: retry)
        let snap = try await outbox2.snapshot()
        #expect(snap.pending.map(\.id) == [ask2.id])
        #expect(snap.pending[0].status == .queued)

        // Now ask2 can be dispatched.
        let d2 = try await outbox2.beginNextSend(verified: grant, nowMs: 3_040)
        #expect(d2?.askID == ask2.id)
    }

    @Test func terminalRefusalAllowsLocalTextRecoveryWithImmutableScopeAndIgnoresStaleCompletion() async throws {
        let store = MemoryOutboxStore()
        let outbox = PhoneOutbox(store: store)
        _ = try await outbox.restore()
        let grant = makeGrant()
        _ = try await outbox.recordVerifiedSession(grant)

        let ask = try await outbox.enqueue(text: "Deploy build", scope: .project(id: "project/2"), nowMs: 4_000)
        let dispatch = try await outbox.beginNextSend(verified: grant, nowMs: 4_010)!

        try await outbox.failSend(dispatch: dispatch, reason: .expired)
        let snap = try await outbox.snapshot()
        #expect(snap.pending.first?.status == .refused(.expired))

        // Recover text preserves original scope.
        let recovered = try await outbox.recoverTextToDraft(askID: ask.id)
        #expect(recovered.text == "Deploy build")
        #expect(recovered.scope == .project(id: "project/2"))

        // Cannot retry terminal entry.
        await #expect(throws: PhoneOutboxError.invalidStateTransition) {
            _ = try await outbox.retryUncertain(askID: ask.id, verified: grant, nowMs: 4_020)
        }

        // Purge/erase, then deliver stale callbacks or delayed mutations: must fail closed and never resurrect.
        try await outbox.purge()
        await #expect(throws: PhoneOutboxError.purged) {
            _ = try await outbox.recordVerifiedSession(makeGrant(pairingID: "pair-2"))
        }
        try await outbox.confirmSent(dispatch: dispatch)
        try await outbox.failSend(dispatch: dispatch, reason: .invalid)
        #expect(store.storedData == nil)
        // Fresh instance after re-pair starts clean.
        let freshOutbox = PhoneOutbox(store: store)
        _ = try await freshOutbox.restore()
        let freshSnap = try await freshOutbox.recordVerifiedSession(makeGrant(pairingID: "pair-2"))
        #expect(freshSnap.pairingID == "pair-2")
        #expect(freshSnap.pending.isEmpty)
    }

    @Test func rejectsUnsupportedReadOnlyAndVanishedProjectWithoutRetargeting() async throws {
        let store = MemoryOutboxStore()
        let outbox = PhoneOutbox(store: store)
        _ = try await outbox.restore()

        // Read-only grant cannot queue offline.
        _ = try await outbox.recordVerifiedSession(makeGrant(fullAccess: false))
        await #expect(throws: PhoneOutboxError.offlineQueueUnsupported) {
            _ = try await outbox.enqueue(text: "Hello", scope: .global, nowMs: 5_000)
        }

        // Missing capability cannot queue offline.
        _ = try await outbox.recordVerifiedSession(makeGrant(capabilities: [PhoneOutboxGrant.workspaceCapability]))
        await #expect(throws: PhoneOutboxError.offlineQueueUnsupported) {
            _ = try await outbox.enqueue(text: "Hello", scope: .global, nowMs: 5_010)
        }

        // Empty pairingID cannot queue offline (fresh unpaired outbox).
        let emptyPairingOutbox = PhoneOutbox(store: MemoryOutboxStore())
        _ = try await emptyPairingOutbox.restore()
        _ = try await emptyPairingOutbox.recordVerifiedSession(makeGrant(pairingID: ""))
        await #expect(throws: PhoneOutboxError.offlineQueueUnsupported) {
            _ = try await emptyPairingOutbox.enqueue(text: "Hello", scope: .global, nowMs: 5_020)
        }

        // Full valid grant allows queueing (explicit rePair to switch to a new pairing).
        let fullGrant = makeGrant(pairingID: "pair-valid")
        _ = try await outbox.rePair(with: fullGrant)
        let askVanished = try await outbox.enqueue(text: "Fix project 2", scope: .project(id: "project/2"), nowMs: 5_030)
        let askGlobal = try await outbox.enqueue(text: "Global ask", scope: .global, nowMs: 5_040)

        // Reconnect with project/2 vanished from current projects: must refuse project/2 rather than retarget.
        let narrowedGrant = makeGrant(pairingID: "pair-valid", projects: [project1])
        let nextDispatch = try await outbox.beginNextSend(verified: narrowedGrant, nowMs: 5_050)
        #expect(nextDispatch?.askID == askGlobal.id)

        let snap = try await outbox.snapshot()
        let vanishedEntry = snap.pending.first { $0.id == askVanished.id }
        #expect(vanishedEntry?.status == .refused(.projectVanished))
    }

    @Test func identityChangeMarksQueuedAndUncertainTerminalAndNeverRevivesOnReconnect() async throws {
        let store = MemoryOutboxStore()
        let outbox = PhoneOutbox(store: store)
        _ = try await outbox.restore()
        let grantA = makeGrant(identity: identityA, pairingID: "pair-a")
        _ = try await outbox.recordVerifiedSession(grantA)

        let q1 = try await outbox.enqueue(text: "Queued ask", scope: .project(id: "project/1"), nowMs: 6_000)
        let q2 = try await outbox.enqueue(text: "Inflight ask", scope: .global, nowMs: 6_010)
        _ = try await outbox.beginNextSend(verified: grantA, nowMs: 6_020) // q1 -> uncertain

        // Wrong pin / identity change!
        let grantB = makeGrant(identity: identityB, pairingID: "pair-b")
        await #expect(throws: PhoneOutboxError.identityMismatch) {
            _ = try await outbox.recordVerifiedSession(grantB)
        }

        let blockedSnap = try await outbox.snapshot()
        #expect(blockedSnap.identityBlocked)
        #expect(blockedSnap.pending.first { $0.id == q1.id }?.status == .refused(.homeChanged))
        #expect(blockedSnap.pending.first { $0.id == q2.id }?.status == .refused(.homeChanged))

        // Blocked from queueing until original verified.
        await #expect(throws: PhoneOutboxError.identityBlocked) {
            _ = try await outbox.enqueue(text: "Blocked", scope: .global, nowMs: 6_030)
        }

        // Original computer reconnects and is verified: clears block, but NEVER revives home_changed entries!
        let unblockedSnap = try await outbox.recordVerifiedSession(grantA)
        #expect(!unblockedSnap.identityBlocked)
        #expect(unblockedSnap.pending.first { $0.id == q1.id }?.status == .refused(.homeChanged))
        #expect(unblockedSnap.pending.first { $0.id == q2.id }?.status == .refused(.homeChanged))
        #expect(try await outbox.beginNextSend(verified: grantA, nowMs: 6_040) == nil)
    }

    @Test func freshRejoinSameComputerAndInterruptedPurgeClearOldPendingAndHistory() async throws {
        let store = MemoryOutboxStore()
        let outbox = PhoneOutbox(store: store)
        _ = try await outbox.restore()
        _ = try await outbox.recordVerifiedSession(makeGrant(pairingID: "pair-1"))
        _ = try await outbox.enqueue(text: "Old ask", scope: .global, nowMs: 7_000)
        try await outbox.cacheRounds([
            PhoneOutboxCachedRound(id: "r1", atMs: 7_000, you: "hi", reply: "hello")!,
        ], for: .global)

        // Fresh rejoin with same pin but new pairingID purges old pending + history.
        let rejoined = try await outbox.rePair(with: makeGrant(pairingID: "pair-2"))
        #expect(rejoined.pending.isEmpty)
        #expect(try await outbox.cachedRounds(for: .global).isEmpty)

        // Test interrupted purge: erase throws after tombstone save.
        _ = try await outbox.enqueue(text: "New ask", scope: .global, nowMs: 7_100)
        store.eraseError = SimulatedStoreError.eraseInterrupted
        await #expect(throws: Error.self) {
            try await outbox.purge()
        }
        // Tombstone was saved on disk before erase failed.
        #expect(store.storedData != nil)

        // Restart with erase working: restore sees pendingPurge tombstone, finishes erase, returns empty!
        store.eraseError = nil
        let afterCrash = PhoneOutbox(store: store)
        let snap = try await afterCrash.restore()
        #expect(snap.identity == nil)
        #expect(snap.pending.isEmpty)
        #expect(store.storedData == nil)
    }

    @Test func lockedOrCorruptStoreFailsClosed() async throws {
        let store = MemoryOutboxStore()
        store.loadError = SimulatedStoreError.locked
        let lockedOutbox = PhoneOutbox(store: store)
        await #expect(throws: PhoneOutboxError.storageUnavailable) {
            _ = try await lockedOutbox.restore()
        }
        await #expect(throws: PhoneOutboxError.storageUnavailable) {
            _ = try await lockedOutbox.enqueue(text: "Test", scope: .global, nowMs: 8_000)
        }

        // Corrupt payload fails closed and does not overwrite.
        store.loadError = nil
        store.storedData = Data("not-valid-json".utf8)
        let corruptOutbox = PhoneOutbox(store: store)
        await #expect(throws: PhoneOutboxError.storageCorrupt) {
            _ = try await corruptOutbox.restore()
        }
        #expect(store.storedData == Data("not-valid-json".utf8))
    }

    @Test func enforcesUTF8ByteBoundaryAndQueueBoundsWithoutDeletingOldAsks() async throws {
        let store = MemoryOutboxStore()
        let outbox = PhoneOutbox(store: store)
        _ = try await outbox.restore()
        _ = try await outbox.recordVerifiedSession(makeGrant())

        // Blank text rejected.
        await #expect(throws: PhoneOutboxError.emptyText) {
            _ = try await outbox.enqueue(text: "   \n\t  ", scope: .global, nowMs: 9_000)
        }

        // Exact 16384 UTF-8 bytes with 4-byte emoji (4096 emojis = 16384 bytes) succeeds.
        let exact = String(repeating: "🚀", count: 4096)
        #expect(exact.utf8.count == 16_384)
        let okAsk = try await outbox.enqueue(text: exact, scope: .global, nowMs: 9_010)
        #expect(okAsk.text.utf8.count == 16_384)

        // 16385+ UTF-8 bytes (4096 emojis + "a" = 16385 bytes) rejected.
        let tooLong = exact + "a"
        await #expect(throws: PhoneOutboxError.textTooLong(utf8Bytes: 16_385, limit: 16_384)) {
            _ = try await outbox.enqueue(text: tooLong, scope: .global, nowMs: 9_020)
        }

        // Discard exact ask, then fill up to maxPendingCount and verify full queue rejects without deleting old asks.
        try await outbox.discard(askID: okAsk.id)
        var ids: [String] = []
        for i in 0..<PhoneOutboxLimits.maxPendingCount {
            let ask = try await outbox.enqueue(text: "Ask \(i)", scope: .global, nowMs: Int64(9_100 + i))
            ids.append(ask.id)
        }
        await #expect(throws: PhoneOutboxError.queueFull) {
            _ = try await outbox.enqueue(text: "Overflow", scope: .global, nowMs: 9_999)
        }
        let snap = try await outbox.snapshot()
        #expect(snap.pending.map(\.id) == ids)
    }

    @Test func boundedHistoryScopedByScopeAndGlobalVsAllProjectsDistinct() async throws {
        let store = MemoryOutboxStore()
        let outbox = PhoneOutbox(store: store)
        _ = try await outbox.restore()
        _ = try await outbox.recordVerifiedSession(makeGrant())

        let globalRounds = [PhoneOutboxCachedRound(id: "g1", atMs: 100, you: "global you", reply: "global reply")!]
        let allRounds = [PhoneOutboxCachedRound(id: "a1", atMs: 100, you: "all you", reply: "all reply")!]
        let p1Rounds = (0..<(PhoneOutboxLimits.maxCachedRoundsPerScope + 10)).map { i in
            PhoneOutboxCachedRound(id: "p-\(i)", atMs: Int64(1_000 + i), you: "u\(i)", reply: "r\(i)")!
        }

        try await outbox.cacheRounds(globalRounds, for: .global)
        try await outbox.cacheRounds(allRounds, for: .allProjects)
        try await outbox.cacheRounds(p1Rounds, for: .project(id: "project/1"))

        let restored = PhoneOutbox(store: store)
        _ = try await restored.restore()
        #expect(try await restored.cachedRounds(for: .global).map(\.id) == ["g1"])
        #expect(try await restored.cachedRounds(for: .allProjects).map(\.id) == ["a1"])

        let cachedP1 = try await restored.cachedRounds(for: .project(id: "project/1"))
        #expect(cachedP1.count == PhoneOutboxLimits.maxCachedRoundsPerScope)
        #expect(cachedP1.first?.id == "p-\(PhoneOutboxLimits.maxCachedRoundsPerScope + 9)")
    }

    @Test func rejectsSilentReapprovalOnChangedPairingIDInRecordAndSendAndBlocksForwardingABA() async throws {
        let store = MemoryOutboxStore()
        let outbox = PhoneOutbox(store: store)
        _ = try await outbox.restore()

        let grantA1 = makeGrant(identity: identityA, pairingID: "pair-a1", projects: [project1])
        _ = try await outbox.recordVerifiedSession(grantA1)
        let q1 = try await outbox.enqueue(text: "Queued for A1", scope: .project(id: "project/1"), nowMs: 10_000)
        let q2 = try await outbox.enqueue(text: "Inflight for A1", scope: .global, nowMs: 10_010)
        _ = try await outbox.beginNextSend(verified: grantA1, nowMs: 10_020) // q1 -> uncertain
        try await outbox.cacheRounds([
            PhoneOutboxCachedRound(id: "r-a1", atMs: 10_000, you: "hi a1", reply: "ok a1")!,
        ], for: .global)

        // Same computer/device (identityA) presents an unexpected different nonempty pairingID ("pair-a2")
        // in recordVerifiedSession: must NOT silently rePair/purge or overwrite projects/history!
        let grantA2 = makeGrant(identity: identityA, pairingID: "pair-a2", projects: [project2])
        await #expect(throws: PhoneOutboxError.identityMismatch) {
            _ = try await outbox.recordVerifiedSession(grantA2)
        }

        let blocked = try await outbox.snapshot()
        #expect(blocked.identityBlocked)
        #expect(blocked.pairingID == "pair-a1")
        #expect(blocked.projects == [project1])
        #expect(blocked.pending.first { $0.id == q1.id }?.status == .refused(.homeChanged))
        #expect(blocked.pending.first { $0.id == q2.id }?.status == .refused(.homeChanged))
        #expect(try await outbox.cachedRounds(for: .global).map(\.id) == ["r-a1"])

        // A -> B -> A: even after original grantA1 reconnects, homeChanged entries are NEVER forwarded.
        let unblocked = try await outbox.recordVerifiedSession(grantA1)
        #expect(!unblocked.identityBlocked)
        #expect(try await outbox.beginNextSend(verified: grantA1, nowMs: 10_030) == nil)

        // Also test beginNextSend and retryUncertain rejecting unexpected different nonempty pairingID!
        let q3 = try await outbox.enqueue(text: "New queued", scope: .global, nowMs: 10_040)
        let d3 = try await outbox.beginNextSend(verified: grantA1, nowMs: 10_050)!
        try await outbox.markTransportLost(dispatch: d3)
        let q4 = try await outbox.enqueue(text: "Waiting queued", scope: .global, nowMs: 10_060)

        await #expect(throws: PhoneOutboxError.identityMismatch) {
            _ = try await outbox.retryUncertain(askID: q3.id, verified: grantA2, nowMs: 10_070)
        }
        let afterRetryMismatch = try await outbox.snapshot()
        #expect(afterRetryMismatch.identityBlocked)
        #expect(afterRetryMismatch.pending.first { $0.id == q3.id }?.status == .refused(.homeChanged))
        #expect(afterRetryMismatch.pending.first { $0.id == q4.id }?.status == .refused(.homeChanged))

        // Unblock with A1, enqueue q5, then test beginNextSend with A2.
        _ = try await outbox.recordVerifiedSession(grantA1)
        let q5 = try await outbox.enqueue(text: "Send mismatch", scope: .global, nowMs: 10_080)
        await #expect(throws: PhoneOutboxError.identityMismatch) {
            _ = try await outbox.beginNextSend(verified: grantA2, nowMs: 10_090)
        }
        let afterBeginMismatch = try await outbox.snapshot()
        #expect(afterBeginMismatch.identityBlocked)
        #expect(afterBeginMismatch.pending.first { $0.id == q5.id }?.status == .refused(.homeChanged))
        #expect(afterBeginMismatch.projects == [project1])

        // Explicit rePair purges old content and authorizes new pairing.
        let repaired = try await outbox.rePair(with: grantA2)
        #expect(!repaired.identityBlocked)
        #expect(repaired.pairingID == "pair-a2")
        #expect(repaired.projects == [project2])
        #expect(repaired.pending.isEmpty)
        #expect(try await outbox.cachedRounds(for: .global).isEmpty)
    }

    @Test func legacyPeerStaysReadableWithoutQueueOrInheritedGrantAndDistinguishesMissingVsRevokedGrant() async throws {
        let store = MemoryOutboxStore()
        let outbox = PhoneOutbox(store: store)
        _ = try await outbox.restore()

        // Legacy peer: no capabilities, empty/missing grant.
        let legacyGrant = makeGrant(pairingID: "   ", fullAccess: true, capabilities: [])
        let legacySnap = try await outbox.recordVerifiedSession(legacyGrant)
        #expect(legacySnap.pairingID == nil)
        #expect(!legacySnap.canQueueOffline)

        // Legacy peer stays readable (history caching works), but cannot queue or auto-deliver.
        try await outbox.cacheRounds([
            PhoneOutboxCachedRound(id: "leg-1", atMs: 11_000, you: "hi", reply: "hello")!,
        ], for: .global)
        #expect(try await outbox.cachedRounds(for: .global).map(\.id) == ["leg-1"])
        await #expect(throws: PhoneOutboxError.offlineQueueUnsupported) {
            _ = try await outbox.enqueue(text: "Should not queue", scope: .global, nowMs: 11_010)
        }
        await #expect(throws: PhoneOutboxError.offlineQueueUnsupported) {
            _ = try await outbox.beginNextSend(verified: legacyGrant, nowMs: 11_020)
        }

        // Now pair with a full grant, queue an ask, then reconnect as legacy (missing grant):
        // must fence (never forget bound grant on downgrade), and a subsequent new full B must also be rejected!
        let fullGrant = makeGrant(pairingID: "pair-full", projects: [project1])
        _ = try await outbox.rePair(with: fullGrant)
        let queued = try await outbox.enqueue(text: "Queued before downgrade", scope: .global, nowMs: 11_030)

        await #expect(throws: PhoneOutboxError.identityMismatch) {
            _ = try await outbox.recordVerifiedSession(legacyGrant)
        }
        let downgradedSnap = try await outbox.snapshot()
        #expect(!downgradedSnap.canQueueOffline)
        #expect(downgradedSnap.identityBlocked)
        #expect(downgradedSnap.pairingID == "pair-full")
        #expect(downgradedSnap.pending.first { $0.id == queued.id }?.status == .refused(.homeChanged))

        let fullGrantB = makeGrant(pairingID: "pair-b", projects: [project1])
        await #expect(throws: PhoneOutboxError.identityMismatch) {
            _ = try await outbox.recordVerifiedSession(fullGrantB)
        }
        await #expect(throws: PhoneOutboxError.identityMismatch) {
            _ = try await outbox.beginNextSend(verified: fullGrantB, nowMs: 11_040)
        }

        // Revoked grant (nonempty pairingID with fullAccess: false) keeps pairingID distinct from nil missing grant.
        let revokedGrant = makeGrant(pairingID: "pair-full", fullAccess: false)
        _ = try await outbox.rePair(with: fullGrant)
        let revokedSnap = try await outbox.recordVerifiedSession(revokedGrant)
        #expect(revokedSnap.pairingID == "pair-full")
        #expect(!revokedSnap.canQueueOffline)
    }

    @Test func failedSecurityUpdateLocksDownPriorStateAndCannotBeResurrectedByReadOrFailedPurge() async throws {
        let store = MemoryOutboxStore()
        let outbox = PhoneOutbox(store: store)
        _ = try await outbox.restore()
        let grantA = makeGrant(identity: identityA, pairingID: "pair-a")
        _ = try await outbox.recordVerifiedSession(grantA)
        _ = try await outbox.enqueue(text: "Must not send after failed security update", scope: .global, nowMs: 12_000)

        // Inject write failure during identity mismatch security update.
        store.saveError = SimulatedStoreError.writeDenied
        let grantB = makeGrant(identity: identityB, pairingID: "pair-b")
        await #expect(throws: PhoneOutboxError.writeFailed) {
            _ = try await outbox.recordVerifiedSession(grantB)
        }

        // Prior loaded state must NEVER remain sendable or readable, even after clearing saveError,
        // and restore() on the locked-down instance must NOT resurrect the stale unblocked disk state.
        store.saveError = nil
        await #expect(throws: PhoneOutboxError.self) {
            _ = try await outbox.snapshot()
        }
        await #expect(throws: PhoneOutboxError.self) {
            _ = try await outbox.beginNextSend(verified: grantA, nowMs: 12_010)
        }
        await #expect(throws: PhoneOutboxError.self) {
            _ = try await outbox.restore()
        }

        // Failed purge (tombstone save error) must throw and lock down prior loaded state.
        let store2 = MemoryOutboxStore()
        let outbox2 = PhoneOutbox(store: store2)
        _ = try await outbox2.restore()
        _ = try await outbox2.recordVerifiedSession(grantA)
        _ = try await outbox2.enqueue(text: "Sensitive ask", scope: .global, nowMs: 12_100)
        store2.saveError = SimulatedStoreError.writeDenied
        await #expect(throws: PhoneOutboxError.writeFailed) {
            try await outbox2.purge()
        }
        store2.saveError = nil
        await #expect(throws: PhoneOutboxError.self) {
            _ = try await outbox2.beginNextSend(verified: grantA, nowMs: 12_110)
        }
        await #expect(throws: PhoneOutboxError.self) {
            _ = try await outbox2.restore()
        }
    }

    @Test func staleCallbackAfterTransportLossRetryOrDiscardIsIgnoredAndFailedFenceWritePreservesState() async throws {
        let store = MemoryOutboxStore()
        let outbox = PhoneOutbox(store: store)
        _ = try await outbox.restore()
        let grant = makeGrant()
        _ = try await outbox.recordVerifiedSession(grant)

        let ask = try await outbox.enqueue(text: "Retryable", scope: .global, nowMs: 13_000)
        let d1 = try await outbox.beginNextSend(verified: grant, nowMs: 13_010)!
        try await outbox.markTransportLost(dispatch: d1)

        // Failed fence write during retryUncertain must leave ask uncertain with no active dispatch.
        store.saveError = SimulatedStoreError.writeDenied
        await #expect(throws: PhoneOutboxError.writeFailed) {
            _ = try await outbox.retryUncertain(askID: ask.id, verified: grant, nowMs: 13_020)
        }
        #expect(try await outbox.snapshot().hasActiveDispatch == false)
        #expect(try await outbox.snapshot().pending.first?.status == .uncertain)

        // Succeed retryUncertain with a new dispatch d2, then deliver stale callback for d1.
        store.saveError = nil
        let d2 = try await outbox.retryUncertain(askID: ask.id, verified: grant, nowMs: 13_030)
        try await outbox.confirmSent(dispatch: d1)
        try await outbox.failSend(dispatch: d1, reason: .expired)
        let snapAfterStale = try await outbox.snapshot()
        #expect(snapAfterStale.hasActiveDispatch)
        #expect(snapAfterStale.pending.first?.status == .uncertain)

        // Confirm d2 removes ask, and stale failSend for d2 after discard/confirm is ignored.
        try await outbox.confirmSent(dispatch: d2)
        try await outbox.failSend(dispatch: d2, reason: .invalid)
        #expect(try await outbox.snapshot().pending.isEmpty)
    }

    @Test func perHomeStagingDirectoryDoesNotDeleteOtherHomeStagedFiles() throws {
        let dir = FileManager.default.temporaryDirectory.appendingPathComponent("outbox-staging-\(UUID().uuidString)")
        defer { try? FileManager.default.removeItem(at: dir) }

        let layoutA = PhoneOutboxStoreLayout.forPairing(folder: dir, digest: "digest-alpha", installID: "install-1")
        let layoutB = PhoneOutboxStoreLayout.forPairing(folder: dir, digest: "digest-beta", installID: "install-1")

        #expect(layoutA.fileURL != layoutB.fileURL)
        #expect(layoutA.stagingURL != layoutB.stagingURL)
        #expect(layoutA.keyAccount != layoutB.keyAccount)

        // Simulate an in-flight staged file in home B's staging directory.
        try FileManager.default.createDirectory(at: layoutB.stagingURL, withIntermediateDirectories: true)
        let bStaged = layoutB.stagingURL.appendingPathComponent("inflight.sealed")
        try Data("home-b-staged".utf8).write(to: bStaged)

        let sealerA = MockOutboxSealer()
        let storeA = PhoneOutboxRawStore(layout: layoutA, sealer: sealerA)
        try storeA.save(Data("home-a-payload".utf8))

        // Saving home A must NOT delete home B's staged file!
        #expect(FileManager.default.fileExists(atPath: bStaged.path))

        // Erasing home A must NOT delete home B's staged file!
        try storeA.erase()
        #expect(FileManager.default.fileExists(atPath: bStaged.path))
    }

    @Test func perInstallStoreIsolatesKeysAcrossInstallsAndLoadNeverCreatesKeyOnLockedOrCorruptData() throws {
        let dir1 = FileManager.default.temporaryDirectory.appendingPathComponent("outbox-install1-\(UUID().uuidString)")
        let dir2 = FileManager.default.temporaryDirectory.appendingPathComponent("outbox-install2-\(UUID().uuidString)")
        defer {
            try? FileManager.default.removeItem(at: dir1)
            try? FileManager.default.removeItem(at: dir2)
        }

        let install1 = try PhoneOutboxStoreLayout.loadOrCreateInstallID(in: dir1)
        let install1Again = try PhoneOutboxStoreLayout.loadOrCreateInstallID(in: dir1)
        let install2 = try PhoneOutboxStoreLayout.loadOrCreateInstallID(in: dir2)
        #expect(install1 == install1Again)
        #expect(install1 != install2)

        let layout1 = PhoneOutboxStoreLayout.forPairing(folder: dir1, digest: "digest-alpha", installID: install1)
        let layout2 = PhoneOutboxStoreLayout.forPairing(folder: dir2, digest: "digest-alpha", installID: install2)
        #expect(layout1.keyAccount != layout2.keyAccount)

        // Load on missing file must NOT create a key.
        let sealer = MockOutboxSealer()
        let store = PhoneOutboxRawStore(layout: layout1, sealer: sealer)
        #expect(try store.load() == nil)
        #expect(sealer.createKeyCalls == 0)

        // Corrupt existing file must fail closed and NEVER create a key.
        try FileManager.default.createDirectory(at: dir1, withIntermediateDirectories: true)
        try Data("corrupt-envelope".utf8).write(to: layout1.fileURL)
        #expect(throws: PhoneOutboxError.storageCorrupt) {
            _ = try store.load()
        }
        #expect(sealer.createKeyCalls == 0)

        // Valid envelope on disk when key is missing/locked must fail closed and NEVER create a key.
        try store.save(Data("secret".utf8))
        #expect(sealer.createKeyCalls == 1)
        sealer.hasKey = false
        #expect(throws: PhoneOutboxError.storageUnavailable) {
            _ = try store.load()
        }
        #expect(sealer.createKeyCalls == 1)
    }

    @Test func loadOrCreateInstallIDThrowsOnCorruptOrDeniedAndHandlesConcurrentCalls() async throws {
        // 1. Corrupt (empty/whitespace) install ID must throw and never overwrite.
        let corruptDir = FileManager.default.temporaryDirectory.appendingPathComponent("outbox-id-corrupt-\(UUID().uuidString)")
        defer { try? FileManager.default.removeItem(at: corruptDir) }
        try FileManager.default.createDirectory(at: corruptDir, withIntermediateDirectories: true)
        let installFile = corruptDir.appendingPathComponent(".outbox-install-id")
        try Data("   \n".utf8).write(to: installFile)
        #expect(throws: PhoneOutboxError.storageCorrupt) {
            _ = try PhoneOutboxStoreLayout.loadOrCreateInstallID(in: corruptDir)
        }
        #expect(try Data(contentsOf: installFile) == Data("   \n".utf8))

        // 2. Denied / unreadable install ID (e.g. directory at .outbox-install-id) must throw and never overwrite.
        let deniedDir = FileManager.default.temporaryDirectory.appendingPathComponent("outbox-id-denied-\(UUID().uuidString)")
        defer { try? FileManager.default.removeItem(at: deniedDir) }
        try FileManager.default.createDirectory(at: deniedDir.appendingPathComponent(".outbox-install-id"), withIntermediateDirectories: true)
        #expect(throws: PhoneOutboxError.storageUnavailable) {
            _ = try PhoneOutboxStoreLayout.loadOrCreateInstallID(in: deniedDir)
        }

        // 3. Concurrent loadOrCreateInstallID calls converge on one identical ID.
        let raceDir = FileManager.default.temporaryDirectory.appendingPathComponent("outbox-id-race-\(UUID().uuidString)")
        defer { try? FileManager.default.removeItem(at: raceDir) }
        let ids = try await withThrowingTaskGroup(of: String.self) { group in
            for _ in 0..<8 {
                group.addTask {
                    try PhoneOutboxStoreLayout.loadOrCreateInstallID(in: raceDir)
                }
            }
            var collected: [String] = []
            for try await id in group {
                collected.append(id)
            }
            return collected
        }
        #expect(Set(ids).count == 1)
    }

    @Test func rawStoreLoadDeniedDoesNotReportEmptyAndEraseEnforcesStagingAndKeyCleanup() async throws {
        let fm = FileManager.default
        let baseDir = fm.temporaryDirectory.appendingPathComponent("outbox-raw-perm-\(UUID().uuidString)")
        let lockedFolder = baseDir.appendingPathComponent("locked", isDirectory: true)
        defer {
            try? fm.setAttributes([.posixPermissions: 0o755], ofItemAtPath: lockedFolder.path)
            try? fm.removeItem(at: baseDir)
        }
        try fm.createDirectory(at: lockedFolder, withIntermediateDirectories: true)

        let layout = PhoneOutboxStoreLayout.forPairing(folder: lockedFolder, digest: "digest-perm", installID: "install-1")
        let sealer = MockOutboxSealer()
        let rawStore = PhoneOutboxRawStore(layout: layout, sealer: sealer)
        try rawStore.save(Data("{\"version\":1}".utf8))

        // Make parent folder unreadable/unsearchable (0o000): load() must throw, NEVER report empty (nil)!
        try fm.setAttributes([.posixPermissions: 0o000], ofItemAtPath: lockedFolder.path)
        #expect(throws: PhoneOutboxError.storageUnavailable) {
            _ = try rawStore.load()
        }
        try fm.setAttributes([.posixPermissions: 0o755], ofItemAtPath: lockedFolder.path)

        // Interrupted staging cleanup: make staging directory read-only (0o555) with a file inside so removeItem fails.
        let stagingChild = layout.stagingURL.appendingPathComponent("leftover.sealed")
        try fm.createDirectory(at: layout.stagingURL, withIntermediateDirectories: true)
        try Data("leftover".utf8).write(to: stagingChild)
        try fm.setAttributes([.posixPermissions: 0o555], ofItemAtPath: layout.stagingURL.path)
        defer { try? fm.setAttributes([.posixPermissions: 0o755], ofItemAtPath: layout.stagingURL.path) }

        #expect(throws: PhoneOutboxError.storageUnavailable) {
            try rawStore.erase()
        }
        try fm.setAttributes([.posixPermissions: 0o755], ofItemAtPath: layout.stagingURL.path)
        try rawStore.erase()
        #expect(!fm.fileExists(atPath: layout.fileURL.path))
        #expect(!fm.fileExists(atPath: layout.stagingURL.path))
        #expect(!sealer.hasKey)

        // Failed erase during rePair must throw and lock down prior state.
        let memStore = MemoryOutboxStore()
        let outbox = PhoneOutbox(store: memStore)
        _ = try await outbox.restore()
        _ = try await outbox.recordVerifiedSession(makeGrant(pairingID: "pair-1"))
        _ = try await outbox.enqueue(text: "Keep safe", scope: .global, nowMs: 14_000)

        memStore.eraseError = SimulatedStoreError.eraseInterrupted
        await #expect(throws: PhoneOutboxError.storageUnavailable) {
            _ = try await outbox.rePair(with: makeGrant(pairingID: "pair-2"))
        }
        memStore.eraseError = nil
        await #expect(throws: PhoneOutboxError.self) {
            _ = try await outbox.snapshot()
        }
    }

    @Test func aggregateCacheCapBoundsTotalRoundsAcrossManyScopesWithoutEvictingPendingAsks() async throws {
        let store = MemoryOutboxStore()
        let outbox = PhoneOutbox(store: store)
        _ = try await outbox.restore()
        _ = try await outbox.recordVerifiedSession(makeGrant())

        // Pending ask must NEVER be evicted to make room for cached rounds.
        let pendingAsk = try await outbox.enqueue(text: "Pending ask survives cache", scope: .global, nowMs: 15_000)

        // Cache 10 rounds in each of 40 scopes (400 rounds total).
        for s in 0..<40 {
            let scope: PhoneOutboxScope = s == 0 ? .global : (s == 1 ? .allProjects : .project(id: "project/\(s)"))
            let rounds = (0..<10).map { r in
                let ts = Int64(s * 100 + r)
                return PhoneOutboxCachedRound(id: "s\(s)-r\(r)", atMs: ts, you: "you-\(s)-\(r)", reply: "reply-\(s)-\(r)")!
            }
            try await outbox.cacheRounds(rounds, for: scope)
        }

        // Count total cached rounds across all 40 scopes.
        var total = 0
        for s in 0..<40 {
            let scope: PhoneOutboxScope = s == 0 ? .global : (s == 1 ? .allProjects : .project(id: "project/\(s)"))
            total += try await outbox.cachedRounds(for: scope).count
        }
        #expect(total == PhoneOutboxLimits.maxCachedRoundsTotal)
        #expect(total == 120)
        // Oldest scopes (0..27) were evicted; newest scopes (28..39, 12 * 10 = 120 rounds) remain.
        #expect(try await outbox.cachedRounds(for: .global).isEmpty)
        #expect(try await outbox.cachedRounds(for: .project(id: "project/39")).count == 10)

        // Pending ask is still intact!
        let snap = try await outbox.snapshot()
        #expect(snap.pending.map(\.id) == [pendingAsk.id])
    }

    @Test func downgradeMissingPairingIDCannotClearBoundPairingOrAdoptNewPairingBAcrossRestart() async throws {
        let store = MemoryOutboxStore()
        let outbox1 = PhoneOutbox(store: store)
        _ = try await outbox1.restore()

        let grantA = makeGrant(identity: identityA, pairingID: "pair-a", projects: [project1])
        _ = try await outbox1.recordVerifiedSession(grantA)
        let q1 = try await outbox1.enqueue(text: "Uncertain from A", scope: .project(id: "project/1"), nowMs: 16_000)
        let q2 = try await outbox1.enqueue(text: "Queued from A", scope: .global, nowMs: 16_010)
        let d1 = try await outbox1.beginNextSend(verified: grantA, nowMs: 16_020)!
        try await outbox1.markTransportLost(dispatch: d1)

        // Persist & restore before downgrade.
        let outbox2 = PhoneOutbox(store: store)
        _ = try await outbox2.restore()

        // Same pins with missing/blank pairingID must fence (never clear bound pairingID or identityBlocked).
        let missingGrant = makeGrant(identity: identityA, pairingID: "   ", fullAccess: true, capabilities: [], projects: [project1])
        await #expect(throws: PhoneOutboxError.identityMismatch) {
            _ = try await outbox2.recordVerifiedSession(missingGrant)
        }
        let afterMissing = try await outbox2.snapshot()
        #expect(afterMissing.identityBlocked)
        #expect(afterMissing.pairingID == "pair-a")
        #expect(afterMissing.pending.first { $0.id == q1.id }?.status == .refused(.homeChanged))
        #expect(afterMissing.pending.first { $0.id == q2.id }?.status == .refused(.homeChanged))

        // Persist & restore after downgrade, then reconnect with B (same pins, different pairingID):
        // must NOT adopt B or send A's pending asks!
        let outbox3 = PhoneOutbox(store: store)
        let restoredAfterMissing = try await outbox3.restore()
        #expect(restoredAfterMissing.identityBlocked)
        #expect(restoredAfterMissing.pairingID == "pair-a")

        let grantB = makeGrant(identity: identityA, pairingID: "pair-b", projects: [project1])
        await #expect(throws: PhoneOutboxError.identityMismatch) {
            _ = try await outbox3.recordVerifiedSession(grantB)
        }
        await #expect(throws: PhoneOutboxError.identityMismatch) {
            _ = try await outbox3.beginNextSend(verified: grantB, nowMs: 16_030)
        }

        // Exact opaque pairingID equality: leading/trailing whitespace must NOT match "pair-a".
        let paddedGrantA = makeGrant(identity: identityA, pairingID: " pair-a ", projects: [project1])
        await #expect(throws: PhoneOutboxError.identityMismatch) {
            _ = try await outbox3.recordVerifiedSession(paddedGrantA)
        }

        // Only re-verifying original exact pairingID ("pair-a") clears the block, while refused entries stay refused.
        let unblocked = try await outbox3.recordVerifiedSession(grantA)
        #expect(!unblocked.identityBlocked)
        #expect(unblocked.pairingID == "pair-a")
        #expect(unblocked.pending.first { $0.id == q1.id }?.status == .refused(.homeChanged))
        #expect(unblocked.pending.first { $0.id == q2.id }?.status == .refused(.homeChanged))
        #expect(try await outbox3.beginNextSend(verified: grantA, nowMs: 16_040) == nil)
    }

    private func tamperEnvelopeCombinedByte(_ raw: Data) throws -> Data {
        struct EnvelopePayload: Codable {
            let version: Int
            var combined: Data
        }
        var envelope = try JSONDecoder().decode(EnvelopePayload.self, from: raw)
        envelope.combined[envelope.combined.count - 1] ^= 0x01
        return try JSONEncoder().encode(envelope)
    }

    @Test func rawStoreDistinguishesDamagedJSONEnvelopeFromTamperedCombinedBytesWithoutCreatingKey() async throws {
        final class AuthMockSealer: PhoneOutboxSealer, @unchecked Sendable {
            private let lock = NSLock()
            var createKeyCalls = 0
            func seal(_ plaintext: Data) throws -> Data {
                lock.withLock { createKeyCalls += 1 }
                return Data("SEALED:".utf8) + plaintext
            }
            func open(_ ciphertext: Data) throws -> Data {
                // Simulate AES-GCM tag verification failure on tampered combined bytes.
                throw PhoneOutboxError.storageUnavailable
            }
            func deleteKey() throws {}
        }

        let dir = FileManager.default.temporaryDirectory.appendingPathComponent("outbox-tamper-\(UUID().uuidString)")
        defer { try? FileManager.default.removeItem(at: dir) }

        let layout = PhoneOutboxStoreLayout.forPairing(folder: dir, digest: "digest-tamper", installID: "install-1")
        let sealer = AuthMockSealer()
        let rawStore = PhoneOutboxRawStore(layout: layout, sealer: sealer)
        try rawStore.save(Data("{\"version\":1}".utf8))
        #expect(sealer.createKeyCalls == 1)

        let raw = try Data(contentsOf: layout.fileURL)

        // (1) Damaged JSON envelope throws .storageCorrupt without creating a key.
        var damagedJSON = raw
        damagedJSON[damagedJSON.count - 1] ^= 0xff
        try damagedJSON.write(to: layout.fileURL)
        #expect(throws: PhoneOutboxError.storageCorrupt) {
            _ = try rawStore.load()
        }
        #expect(sealer.createKeyCalls == 1)

        // (2) Valid JSON with 1 bit flipped in decoded base64 combined bytes reaches sealer.open -> .storageUnavailable.
        let tamperedCombined = try tamperEnvelopeCombinedByte(raw)
        try tamperedCombined.write(to: layout.fileURL)
        #expect(throws: PhoneOutboxError.storageUnavailable) {
            _ = try rawStore.load()
        }
        #expect(sealer.createKeyCalls == 1)
    }

    #if canImport(CryptoKit) && canImport(Security)
    @Test func encryptedStoreRoundTripTamperAndErase() async throws {
        final class MemoryKeyProvider: PhoneOutboxKeyProvider, @unchecked Sendable {
            var key: SymmetricKey? = SymmetricKey(size: .bits256)
            var createKeyCalls = 0
            func loadKey() throws -> SymmetricKey? { key }
            func loadOrCreateKey() throws -> SymmetricKey {
                if let key { return key }
                createKeyCalls += 1
                let created = SymmetricKey(size: .bits256)
                key = created
                return created
            }
            func deleteKey() throws { key = nil }
        }

        let dir = FileManager.default.temporaryDirectory.appendingPathComponent("outbox-store-\(UUID().uuidString)")
        defer { try? FileManager.default.removeItem(at: dir) }

        let keyProvider = MemoryKeyProvider()
        let store = PhoneOutboxStore(folder: dir, fileName: "outbox.sealed", keyProvider: keyProvider)
        let outbox = PhoneOutbox(store: store)
        _ = try await outbox.restore()
        _ = try await outbox.recordVerifiedSession(makeGrant())
        let ask = try await outbox.enqueue(text: "Secret offline ask", scope: .global, nowMs: 1_234)

        // Ciphertext on disk must not contain plaintext.
        let fileURL = dir.appendingPathComponent("outbox.sealed")
        let raw = try Data(contentsOf: fileURL)
        #expect(raw.range(of: Data("Secret offline ask".utf8)) == nil)
        #expect(try fileURL.resourceValues(forKeys: [.isExcludedFromBackupKey]).isExcludedFromBackup == true)

        // Round-trip from disk.
        let outbox2 = PhoneOutbox(store: store)
        let snap = try await outbox2.restore()
        #expect(snap.pending.map(\.id) == [ask.id])

        // (1) Damaged JSON envelope fails closed with .storageCorrupt and never regenerates the key.
        var damagedJSON = raw
        damagedJSON[damagedJSON.count - 1] ^= 0xff
        try damagedJSON.write(to: fileURL)
        let outboxDamaged = PhoneOutbox(store: store)
        await #expect(throws: PhoneOutboxError.storageCorrupt) {
            _ = try await outboxDamaged.restore()
        }
        #expect(keyProvider.createKeyCalls == 0)

        // (2) Valid JSON with one bit flipped in decoded base64 combined bytes forces AES-GCM auth failure (.storageUnavailable).
        let tamperedCombined = try tamperEnvelopeCombinedByte(raw)
        try tamperedCombined.write(to: fileURL)
        let outboxTampered = PhoneOutbox(store: store)
        await #expect(throws: PhoneOutboxError.storageUnavailable) {
            _ = try await outboxTampered.restore()
        }
        #expect(keyProvider.createKeyCalls == 0)

        // Key loss fails closed.
        try raw.write(to: fileURL)
        keyProvider.key = nil
        let outboxKeyLost = PhoneOutbox(store: store)
        await #expect(throws: PhoneOutboxError.storageUnavailable) {
            _ = try await outboxKeyLost.restore()
        }
        #expect(keyProvider.createKeyCalls == 0)

        // Erase removes file.
        try store.erase()
        #expect(!FileManager.default.fileExists(atPath: fileURL.path))
    }
    #endif

    @Test func purgeClosesInstanceAndBlocksDelayedMutationsAndResurrection() async throws {
        let store = MemoryOutboxStore()
        let outbox = PhoneOutbox(store: store)
        _ = try await outbox.restore()
        let grant = makeGrant()
        _ = try await outbox.recordVerifiedSession(grant)
        _ = try await outbox.enqueue(text: "Before purge", scope: .global, nowMs: 1_000)

        try await outbox.purge()
        // Idempotent purge remains valid.
        try await outbox.purge()
        #expect(store.storedData == nil)

        // All delayed mutations on the purged instance fail closed and never write to store.
        await #expect(throws: PhoneOutboxError.purged) {
            _ = try await outbox.recordVerifiedSession(makeGrant(pairingID: "pair-2"))
        }
        await #expect(throws: PhoneOutboxError.purged) {
            try await outbox.cacheRounds([PhoneOutboxCachedRound(id: "r1", atMs: 10, you: "hi")!], for: .global)
        }
        await #expect(throws: PhoneOutboxError.purged) {
            _ = try await outbox.enqueue(text: "After purge", scope: .global, nowMs: 2_000)
        }
        await #expect(throws: PhoneOutboxError.purged) {
            _ = try await outbox.rePair(with: makeGrant(pairingID: "pair-2"))
        }
        await #expect(throws: PhoneOutboxError.purged) {
            _ = try await outbox.restore()
        }
        #expect(store.storedData == nil)

        // Even if a fresh instance pairs on the same store, the old purged instance cannot overwrite it.
        let fresh = PhoneOutbox(store: store)
        _ = try await fresh.restore()
        _ = try await fresh.recordVerifiedSession(makeGrant(pairingID: "pair-2"))
        _ = try await fresh.enqueue(text: "Fresh ask", scope: .global, nowMs: 3_000)
        await #expect(throws: PhoneOutboxError.purged) {
            try await outbox.cacheRounds([PhoneOutboxCachedRound(id: "r2", atMs: 20, you: "stale")!], for: .global)
        }
        let freshSnap = try await fresh.snapshot()
        #expect(freshSnap.pending.map(\.text) == ["Fresh ask"])
        #expect(try await fresh.cachedRounds(for: .global).isEmpty)

        // Purge with erase failure still atomically closes the instance so no later mutation can resurrect it.
        let store2 = MemoryOutboxStore()
        let outbox2 = PhoneOutbox(store: store2)
        _ = try await outbox2.restore()
        _ = try await outbox2.recordVerifiedSession(grant)
        store2.eraseError = SimulatedStoreError.eraseInterrupted
        await #expect(throws: PhoneOutboxError.storageUnavailable) {
            try await outbox2.purge()
        }
        store2.eraseError = nil
        await #expect(throws: PhoneOutboxError.purged) {
            _ = try await outbox2.recordVerifiedSession(grant)
        }
    }

    @Test func verifiedReadOnlyDowngradeRevokesQueuedAndUncertainAcrossRestart() async throws {
        let store = MemoryOutboxStore()
        let outbox = PhoneOutbox(store: store)
        _ = try await outbox.restore()
        let fullGrant = makeGrant(pairingID: "pair-1", fullAccess: true)
        _ = try await outbox.recordVerifiedSession(fullGrant)

        let uncertainAsk = try await outbox.enqueue(text: "Uncertain ask", scope: .project(id: "project/1"), nowMs: 1_000)
        let dispatch = try await outbox.beginNextSend(verified: fullGrant, nowMs: 1_010)!
        try await outbox.markTransportLost(dispatch: dispatch)
        let queuedAsk = try await outbox.enqueue(text: "Queued ask", scope: .global, nowMs: 1_020)

        // Missing capability alone (with fullAccess: true) holds entries without revoking them.
        let missingCapGrant = makeGrant(
            pairingID: "pair-1",
            fullAccess: true,
            capabilities: [PhoneOutboxGrant.workspaceCapability]
        )
        let heldSnap = try await outbox.recordVerifiedSession(missingCapGrant)
        #expect(!heldSnap.canQueueOffline)
        #expect(heldSnap.pending.first(where: { $0.id == uncertainAsk.id })?.status == .uncertain)
        #expect(heldSnap.pending.first(where: { $0.id == queuedAsk.id })?.status == .queued)

        // Verified downgrade to read-only revokes both queued and uncertain entries permanently.
        let readOnlyGrant = makeGrant(pairingID: "pair-1", fullAccess: false)
        let downgradedSnap = try await outbox.recordVerifiedSession(readOnlyGrant)
        #expect(!downgradedSnap.canQueueOffline)
        #expect(downgradedSnap.pending.first(where: { $0.id == uncertainAsk.id })?.status == .refused(.revoked))
        #expect(downgradedSnap.pending.first(where: { $0.id == queuedAsk.id })?.status == .refused(.revoked))

        // Restart and restore full access: old entries remain terminal .refused(.revoked) and never drain or retry.
        let restarted = PhoneOutbox(store: store)
        _ = try await restarted.restore()
        let restoredFull = try await restarted.recordVerifiedSession(fullGrant)
        #expect(restoredFull.canQueueOffline)
        #expect(try await restarted.beginNextSend(verified: fullGrant, nowMs: 2_000) == nil)
        await #expect(throws: PhoneOutboxError.invalidStateTransition) {
            _ = try await restarted.retryUncertain(askID: uncertainAsk.id, verified: fullGrant, nowMs: 2_010)
        }
        let recovered = try await restarted.recoverTextToDraft(askID: queuedAsk.id)
        #expect(recovered.text == "Queued ask")
        #expect(recovered.scope == .global)
    }

    @Test func copyToDraftRejectsQueuedAndUncertainAndSucceedsOnlyForRefused() async throws {
        let store = MemoryOutboxStore()
        let outbox = PhoneOutbox(store: store)
        _ = try await outbox.restore()
        let grant = makeGrant()
        _ = try await outbox.recordVerifiedSession(grant)

        let queued = try await outbox.enqueue(text: "Still queued", scope: .global, nowMs: 1_000)
        let uncertain = try await outbox.enqueue(text: "In flight", scope: .project(id: "project/1"), nowMs: 1_010)
        _ = try await outbox.beginNextSend(verified: grant, nowMs: 1_020)

        await #expect(throws: PhoneOutboxError.invalidStateTransition) {
            _ = try await outbox.recoverTextToDraft(askID: queued.id)
        }
        await #expect(throws: PhoneOutboxError.invalidStateTransition) {
            _ = try await outbox.recoverTextToDraft(askID: uncertain.id)
        }

        // After markIdentityChanged, both become .refused(.homeChanged) and can be copied to draft.
        _ = try await outbox.markIdentityChanged()
        let recoveredQueued = try await outbox.recoverTextToDraft(askID: queued.id)
        #expect(recoveredQueued.text == "Still queued")
        #expect(recoveredQueued.scope == .global)
    }

    @Test func transientRestoreFailureDoesNotPermanentlyLockOutStore() async throws {
        let store = MemoryOutboxStore()
        let outbox = PhoneOutbox(store: store)
        _ = try await outbox.restore()
        _ = try await outbox.recordVerifiedSession(makeGrant())
        let ask = try await outbox.enqueue(text: "Protected ask", scope: .global, nowMs: 1_000)

        let restarted = PhoneOutbox(store: store)
        store.loadError = PhoneOutboxError.storageUnavailable
        await #expect(throws: PhoneOutboxError.storageUnavailable) {
            _ = try await restarted.restore()
        }
        store.loadError = nil
        let snap = try await restarted.restore()
        #expect(snap.pending.map(\.id) == [ask.id])
    }
}
