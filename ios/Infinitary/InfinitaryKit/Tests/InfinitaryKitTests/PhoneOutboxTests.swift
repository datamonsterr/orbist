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

        // Purge/erase, then deliver a stale completion from the old dispatch: must not resurrect or mutate.
        try await outbox.purge()
        _ = try await outbox.recordVerifiedSession(makeGrant(pairingID: "pair-2"))
        try await outbox.confirmSent(dispatch: dispatch)
        try await outbox.failSend(dispatch: dispatch, reason: .invalid)
        let afterStale = try await outbox.snapshot()
        #expect(afterStale.pairingID == "pair-2")
        #expect(afterStale.pending.isEmpty)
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

        // Empty pairingID cannot queue offline.
        _ = try await outbox.recordVerifiedSession(makeGrant(pairingID: ""))
        await #expect(throws: PhoneOutboxError.offlineQueueUnsupported) {
            _ = try await outbox.enqueue(text: "Hello", scope: .global, nowMs: 5_020)
        }

        // Full valid grant allows queueing.
        let fullGrant = makeGrant(pairingID: "pair-valid")
        _ = try await outbox.recordVerifiedSession(fullGrant)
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

    #if canImport(CryptoKit) && canImport(Security)
    @Test func encryptedStoreRoundTripTamperAndErase() async throws {
        final class MemoryKeyProvider: PhoneOutboxKeyProvider, @unchecked Sendable {
            var key: SymmetricKey? = SymmetricKey(size: .bits256)
            func loadOrCreateKey() throws -> SymmetricKey {
                guard let key else { throw PhoneOutboxError.storageUnavailable }
                return key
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

        // Tampering ciphertext fails closed.
        var tampered = raw
        tampered[tampered.count - 1] ^= 0xff
        try tampered.write(to: fileURL)
        let outboxTampered = PhoneOutbox(store: store)
        await #expect(throws: PhoneOutboxError.storageUnavailable) {
            _ = try await outboxTampered.restore()
        }

        // Key loss fails closed.
        try raw.write(to: fileURL)
        keyProvider.key = nil
        let outboxKeyLost = PhoneOutbox(store: store)
        await #expect(throws: PhoneOutboxError.storageUnavailable) {
            _ = try await outboxKeyLost.restore()
        }

        // Erase removes file.
        try store.erase()
        #expect(!FileManager.default.fileExists(atPath: fileURL.path))
    }
    #endif
}
