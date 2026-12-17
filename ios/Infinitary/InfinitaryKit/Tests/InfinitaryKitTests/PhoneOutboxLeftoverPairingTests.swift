import Foundation
import Testing
@testable import InfinitaryKit

/// Kit-level evidence for the app-level purge gap (see PhoneOutboxLifecycleTests). These checks pass at fa46557f.
/// They show what follows when `PhoneModel` skips the purge for a home without a loaded coordinator. The per-install
/// file is chosen only by host pin, phone pin and install, so a same-pin re-pair reads the old pairing back. The new
/// pairing ID then blocks the outbox on every grant, because only an explicit purge or `rePair` clears the old
/// record, and the app calls neither.
private final class LeftoverStore: PhoneOutboxBackingStore, @unchecked Sendable {
    private let lock = NSLock()
    private var data: Data?
    func load() throws -> Data? { lock.withLock { data } }
    func save(_ data: Data) throws { lock.withLock { self.data = data } }
    func erase() throws { lock.withLock { data = nil } }
}

struct PhoneOutboxLeftoverPairingTests {
    private let identity = PhoneOutboxIdentity(hostPin: "host-pin-same", phonePin: "phone-pin-same")!

    private func grant(_ pairingID: String) -> PhoneOutboxGrant {
        PhoneOutboxGrant(
            identity: identity,
            pairingID: pairingID,
            fullAccess: true,
            capabilities: [PhoneOutboxGrant.workspaceCapability, PhoneOutboxGrant.keyedAsksCapability],
            projects: [PhoneOutboxProject(id: "project/old", key: "OLD", name: "Old")!],
            contactAtMs: 1_000
        )
    }

    #if canImport(CryptoKit) && canImport(Security)
    @Test func aSamePinRePairOpensTheSameSealedFileAndKey() {
        let folder = URL(fileURLWithPath: NSTemporaryDirectory(), isDirectory: true)
        let before = PhoneOutboxStoreLayout.forPairing(folder: folder, identity: identity, installID: "install-1")
        let after = PhoneOutboxStoreLayout.forPairing(folder: folder, identity: identity, installID: "install-1")
        #expect(before == after)
    }
    #endif

    @Test func anUnpurgedOutboxRestoresTheOldPairingThenBlocksTheNewOneOnEveryGrant() async throws {
        let store = LeftoverStore()
        let old = PhoneOutbox(store: store)
        _ = try await old.restore()
        _ = try await old.recordVerifiedSession(grant("pairing-old"))
        _ = try await old.enqueue(text: "Old ask", scope: .allProjects, nowMs: 2_000)
        try await old.cacheRounds([PhoneOutboxCachedRound(id: "old-round", atMs: 1_500, you: "Old words")!], for: .allProjects)

        // The same pin joined again with no purge: a new instance over the same file.
        let rePaired = PhoneOutbox(store: store)
        let restored = try await rePaired.restore()
        #expect(restored.pending.map(\.text) == ["Old ask"])
        #expect(restored.pairingID == "pairing-old")
        #expect(restored.canQueueOffline)
        #expect(try await rePaired.cachedRounds(for: .allProjects).map(\.id) == ["old-round"])

        await #expect(throws: PhoneOutboxError.identityMismatch) {
            _ = try await rePaired.recordVerifiedSession(grant("pairing-new"))
        }
        await #expect(throws: PhoneOutboxError.identityMismatch) {
            _ = try await rePaired.recordVerifiedSession(grant("pairing-new"))
        }
        let blocked = try await rePaired.snapshot()
        #expect(blocked.identityBlocked)
        #expect(!blocked.canQueueOffline)
        #expect(blocked.pending.map(\.status) == [.refused(.homeChanged)])

        // The purge the app must run for that pin, loaded or not, gives the new pairing a clean, queueable outbox.
        try await rePaired.purge()
        let fresh = PhoneOutbox(store: store)
        #expect(try await fresh.restore().pending.isEmpty)
        let verified = try await fresh.recordVerifiedSession(grant("pairing-new"))
        #expect(verified.canQueueOffline)
        #expect(!verified.identityBlocked)
        #expect(try await fresh.cachedRounds(for: .allProjects).isEmpty)
    }
}

private final class FailingEraseStore: PhoneOutboxBackingStore, @unchecked Sendable {
    struct EraseFailure: Error {}
    private let lock = NSLock()
    private var data: Data?
    var failSave = false
    var failErase = false

    func load() throws -> Data? { lock.withLock { data } }
    func save(_ data: Data) throws {
        try lock.withLock {
            if failSave { throw EraseFailure() }
            self.data = data
        }
    }
    func erase() throws {
        try lock.withLock {
            if failErase { throw EraseFailure() }
            data = nil
        }
    }
}

private struct DummySealer: PhoneOutboxSealer {
    func seal(_ plaintext: Data) throws -> Data { plaintext }
    func open(_ ciphertext: Data) throws -> Data { ciphertext }
    func deleteKey() throws {}
}

struct PhoneOutboxStoreLayoutLifecycleTests {
    @Test func existingInstallIDDoesNotCreateMissingFolderOrFile() throws {
        let folder = FileManager.default.temporaryDirectory
            .appendingPathComponent("orbist-outbox-layout-\(UUID().uuidString)", isDirectory: true)
        defer { try? FileManager.default.removeItem(at: folder) }

        #expect(try PhoneOutboxStoreLayout.existingInstallID(in: folder) == nil)
        #expect(!FileManager.default.fileExists(atPath: folder.path))

        let created = try PhoneOutboxStoreLayout.loadOrCreateInstallID(in: folder)
        #expect(!created.isEmpty)
        #expect(try PhoneOutboxStoreLayout.existingInstallID(in: folder) == created)
    }

    @Test func eraseUnkeptFilesRemovesOrphanedOutboxesAndStagingWhilePreservingKeptAndInstallID() throws {
        let folder = FileManager.default.temporaryDirectory
            .appendingPathComponent("orbist-outbox-sweep-\(UUID().uuidString)", isDirectory: true)
        defer { try? FileManager.default.removeItem(at: folder) }

        let installID = try PhoneOutboxStoreLayout.loadOrCreateInstallID(in: folder)
        let keptLayout = PhoneOutboxStoreLayout.forPairing(folder: folder, digest: String(repeating: "a", count: 64), installID: installID)
        let orphanLayout = PhoneOutboxStoreLayout.forPairing(folder: folder, digest: String(repeating: "b", count: 64), installID: installID)

        let keptStore = PhoneOutboxRawStore(layout: keptLayout, sealer: DummySealer())
        let orphanStore = PhoneOutboxRawStore(layout: orphanLayout, sealer: DummySealer())
        try keptStore.save(Data("kept".utf8))
        try orphanStore.save(Data("orphan".utf8))
        try FileManager.default.createDirectory(at: orphanLayout.stagingURL, withIntermediateDirectories: true)
        let unrelated = folder.appendingPathComponent("notes.txt")
        try Data("keep-me".utf8).write(to: unrelated)

        try PhoneOutboxStoreLayout.eraseUnkeptFiles(in: folder, keepingLayouts: [keptLayout])

        #expect(FileManager.default.fileExists(atPath: keptLayout.fileURL.path))
        #expect(!FileManager.default.fileExists(atPath: orphanLayout.fileURL.path))
        #expect(!FileManager.default.fileExists(atPath: orphanLayout.stagingURL.path))
        #expect(try PhoneOutboxStoreLayout.existingInstallID(in: folder) == installID)
        #expect(FileManager.default.fileExists(atPath: unrelated.path))
    }
}

@MainActor
struct PhoneOutboxCoordinatorLifecycleTests {
    private let identity = PhoneOutboxIdentity(hostPin: "host-pin-coord", phonePin: "phone-pin-coord")!

    private func grant(_ pairingID: String) -> PhoneOutboxGrant {
        PhoneOutboxGrant(
            identity: identity,
            pairingID: pairingID,
            fullAccess: true,
            capabilities: [PhoneOutboxGrant.workspaceCapability, PhoneOutboxGrant.keyedAsksCapability],
            projects: [PhoneOutboxProject(id: "project/1", key: "ONE", name: "One")!],
            contactAtMs: 1_000
        )
    }

    @Test func beginPurgeFencesLateWritesAndReconnectPreservesData() async throws {
        let store = FailingEraseStore()
        let outbox = PhoneOutbox(store: store)
        let coordinator = PhoneOutboxSessionCoordinator(identity: identity, outbox: outbox)
        await coordinator.restore()

        let token = ObjectIdentifier(NSObject())
        coordinator.bindTransport(
            token: token,
            inReach: { true },
            boardFresh: { true },
            pairingID: { "pairing-1" },
            sendAsk: { _, _, _ in PhoneAnswer(ok: true, text: nil) }
        )
        await coordinator.handleVerifiedGrant(grant("pairing-1"), boardFresh: true, sessionToken: token)
        _ = try await coordinator.enqueue(text: "Keep across disconnect", scope: .allProjects, nowMs: 2_000)

        // Temporary disconnect and switch/unbind must preserve data.
        coordinator.handleDisconnected(sessionToken: token)
        coordinator.unbind()
        #expect(!coordinator.isPurged)
        #expect(coordinator.pending.map(\.text) == ["Keep across disconnect"])

        // Synchronous beginPurge fences late writes and clears state immediately.
        coordinator.beginPurge()
        #expect(coordinator.isPurged)
        #expect(coordinator.pending.isEmpty)
        #expect(coordinator.storageError == .purged)
        await coordinator.cacheConversationRounds([PhoneConversationRound(cached: PhoneOutboxCachedRound(id: "late", atMs: 3_000, you: "Late", reply: nil)!)], for: nil)
        #expect(await coordinator.loadCachedConversationRounds(for: nil).isEmpty)
    }

    @Test func purgeThrowingFailsClosedWhenEraseFails() async throws {
        let store = FailingEraseStore()
        store.failSave = true
        store.failErase = true
        let coordinator = PhoneOutboxSessionCoordinator(identity: identity, outbox: PhoneOutbox(store: store))

        do {
            try await coordinator.purgeThrowing()
            Issue.record("Expected purgeThrowing to propagate erase failure")
        } catch {
            #expect(coordinator.isPurged)
            #expect(coordinator.storageError == .purged)
        }
    }
}
