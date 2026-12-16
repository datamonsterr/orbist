import Foundation
import Testing
@testable import InfinitaryKit

private final class CoordinatorMemoryStore: PhoneOutboxBackingStore, @unchecked Sendable {
    private let lock = NSLock()
    var storedData: Data?
    var saveDelay: Duration?
    var saveError: Error?

    func load() throws -> Data? {
        lock.withLock { storedData }
    }

    func save(_ data: Data) throws {
        if let delay = lock.withLock({ saveDelay }) {
            Thread.sleep(forTimeInterval: Double(delay.components.seconds) + Double(delay.components.attoseconds) / 1e18)
        }
        try lock.withLock {
            if let saveError { throw saveError }
            storedData = data
        }
    }

    func erase() throws {
        lock.withLock { storedData = nil }
    }
}

@Suite(.timeLimit(.minutes(1)))
@MainActor
struct PhoneOutboxCoordinatorTests {
    private let identityA = PhoneOutboxIdentity(hostPin: "host-a", phonePin: "phone-1")!

    private func poll(_ condition: @MainActor () -> Bool) async -> Bool {
        let deadline = ContinuousClock.now.advanced(by: .seconds(5))
        while !condition() {
            if Task.isCancelled || ContinuousClock.now >= deadline { return false }
            try? await Task.sleep(for: .milliseconds(1))
        }
        return true
    }

    private func makeGrant(
        pairingID: String = "pair-1",
        fullAccess: Bool = true,
        capabilities: Set<String> = [PhoneOutboxGrant.workspaceCapability, PhoneOutboxGrant.keyedAsksCapability],
        projects: [PhoneOutboxProject] = [
            PhoneOutboxProject(id: "project/1", key: "PRJ1", name: "Moonrise")!,
            PhoneOutboxProject(id: "project/2", key: "PRJ2", name: "Observatory")!,
        ]
    ) -> PhoneOutboxGrant {
        PhoneOutboxGrant(
            identity: identityA,
            pairingID: pairingID,
            fullAccess: fullAccess,
            capabilities: capabilities,
            projects: projects,
            contactAtMs: 1_700_000_000_000
        )
    }

    @Test func scopeWireFocusedProjectIdAndFilterMatching() {
        #expect(PhoneOutboxScope.allProjects.wireFocusedProjectId == nil)
        #expect(PhoneOutboxScope.global.wireFocusedProjectId == nil)
        #expect(PhoneOutboxScope.project(id: "project/1").wireFocusedProjectId == "project/1")

        #expect(PhoneOutboxScope.allProjects.matches(filterFocus: nil))
        #expect(PhoneOutboxScope.global.matches(filterFocus: nil))
        #expect(PhoneOutboxScope.project(id: "project/1").matches(filterFocus: nil))

        #expect(PhoneOutboxScope.allProjects.matches(filterFocus: "global"))
        #expect(PhoneOutboxScope.global.matches(filterFocus: "global"))
        #expect(!PhoneOutboxScope.project(id: "project/1").matches(filterFocus: "global"))

        #expect(!PhoneOutboxScope.global.matches(filterFocus: "project/1"))
        #expect(PhoneOutboxScope.project(id: "project/1").matches(filterFocus: "project/1"))
        #expect(!PhoneOutboxScope.project(id: "project/2").matches(filterFocus: "project/1"))
    }

    @Test func safeCachedRoundsStripsSecretsMediaAndWithdrawnRounds() throws {
        let json: [[String: Any]] = [
            [
                "id": "r-msg",
                "at": 10_000,
                "kind": "message",
                "you": "Check Moonrise",
                "words": "Check Moonrise",
                "reply": ["text": "Done", "words": "All checks passed."],
                "sent": ["owner": [:], "pictures": [["id": "p1", "name": "img.jpg", "mimeType": "image/jpeg", "bytes": 420]]],
                "files": [["name": "secret.txt", "bytes": 100, "pasted": false]],
            ],
            [
                "id": "r-taken-back",
                "at": 9_000,
                "kind": "message",
                "you": "Private oops",
                "takenBack": true,
            ],
            [
                "id": "r-withdrawn",
                "at": 8_000,
                "kind": "message",
                "you": "Withdrawn ask",
                "reply": ["text": "reverted", "withdrawn": true],
            ],
            [
                "id": "r-choice",
                "at": 7_000,
                "kind": "choice",
                "label": "Approve secret",
                "card": ["id": "c1", "title": "API Key", "presentation": "decision"],
                "answer": ["who": "captain", "text": "sk-secret-value", "at": 7_001],
            ],
            [
                "id": "r-card-reply",
                "at": 6_000,
                "kind": "reply",
                "you": "Follow up",
                "card": ["id": "c2", "title": "Token", "presentation": "decision"],
                "reply": ["text": "Got it"],
                "answer": ["who": "captain", "text": "secret-answer-never-cache", "at": 6_001],
            ],
        ]
        let data = try JSONSerialization.data(withJSONObject: json)
        let decoded = try JSONDecoder().decode([PhoneConversationRound].self, from: data)
        let safe = PhoneConversation.safeCachedRounds(from: decoded)

        #expect(safe.map(\.id) == ["r-msg", "r-card-reply"])
        #expect(safe[0].you == "Check Moonrise")
        #expect(safe[0].reply == "All checks passed.")
        #expect(safe[1].you == "Follow up")
        #expect(safe[1].reply == "Got it")

        let restored = safe.map(PhoneConversationRound.init(cached:))
        #expect(restored[0].sent == nil)
        #expect(restored[0].files.isEmpty)
        #expect(restored[1].answer == nil)
    }

    @Test func coordinatorEnqueuePreservesImmutableScopeAndDraftOnWriteFailure() async throws {
        let store = CoordinatorMemoryStore()
        let outbox = PhoneOutbox(store: store)
        let coordinator = PhoneOutboxSessionCoordinator(identity: identityA, outbox: outbox)
        await coordinator.restore()
        _ = try await outbox.recordVerifiedSession(makeGrant())
        await coordinator.restore()

        var drafts = PhoneComposerDrafts<String>()
        let key1 = PhoneComposerDraftKey(homeId: "host-a", projectId: "project/1")
        let key2 = PhoneComposerDraftKey(homeId: "host-a", projectId: "project/2")
        drafts.setText("First ask", for: key1)
        drafts.setPhotos(["photo-1"], for: key1)

        // Simulate write failure: draft text and photos must remain untouched.
        store.saveError = PhoneOutboxError.writeFailed
        await #expect(throws: PhoneOutboxError.writeFailed) {
            _ = try await coordinator.enqueue(text: drafts.draft(for: key1).text, scope: .focused(key1.projectId), nowMs: 1_000)
        }
        #expect(drafts.draft(for: key1).text == "First ask")
        #expect(drafts.draft(for: key1).photos == ["photo-1"])

        // Clear error and enqueue with immutable snapshot while user switches scope and types in key2.
        store.saveError = nil
        let capturedText = drafts.draft(for: key1).text
        let capturedScope = PhoneOutboxScope.focused(key1.projectId)
        let ask = try await coordinator.enqueue(text: capturedText, scope: capturedScope, nowMs: 2_000)
        drafts.setText("Second ask in project 2", for: key2)

        // Clearing key1 text after persistence preserves key1 photos and key2 draft.
        if drafts.draft(for: key1).text == capturedText {
            drafts.setText("", for: key1)
        }
        #expect(ask.scope == .project(id: "project/1"))
        #expect(drafts.draft(for: key1).text.isEmpty)
        #expect(drafts.draft(for: key1).photos == ["photo-1"])
        #expect(drafts.draft(for: key2).text == "Second ask in project 2")
        #expect(coordinator.pending.count == 1)
    }

    @Test func coordinatorPurgeCancelsAndPreventsHistoryOrAskResurrection() async throws {
        let store = CoordinatorMemoryStore()
        let outbox = PhoneOutbox(store: store)
        let coordinator = PhoneOutboxSessionCoordinator(identity: identityA, outbox: outbox)
        await coordinator.restore()
        _ = try await outbox.recordVerifiedSession(makeGrant())
        await coordinator.restore()

        _ = try await coordinator.enqueue(text: "Queued before purge", scope: .global, nowMs: 1_000)
        let round = PhoneOutboxCachedRound(id: "r1", atMs: 500, you: "Cached", reply: "Reply")!
        await coordinator.cacheConversationRounds([PhoneConversationRound(cached: round)], for: nil)
        #expect(await coordinator.loadCachedConversationRounds(for: nil).count == 1)

        await coordinator.purge()
        #expect(coordinator.isPurged)
        #expect(coordinator.pending.isEmpty)
        #expect(store.storedData == nil)
        #expect(await coordinator.loadCachedConversationRounds(for: nil).isEmpty)
        await #expect(throws: PhoneOutboxError.purged) {
            _ = try await coordinator.enqueue(text: "After purge", scope: .global, nowMs: 2_000)
        }
        await coordinator.cacheConversationRounds([PhoneConversationRound(cached: round)], for: nil)
        #expect(store.storedData == nil)
    }

    @Test func coordinatorDelayedBoardFifoDrainDroppedAckRetryAndDowngrade() async throws {
        @MainActor final class FakeTransportState {
            var inReach = false
            var boardFresh = false
            var pairingID: String? = "pair-1"
            var sendOutcomes: [Result<Bool, Error>] = [.success(true), .failure(URLError(.networkConnectionLost)), .success(true)]
            var sentPayloads: [(text: String, focusedProjectId: String?, key: String)] = []
            var restoredProjects: [PhoneOutboxProject] = []
            var clearedOffline = false
        }

        let store = CoordinatorMemoryStore()
        let outbox = PhoneOutbox(store: store)
        let coordinator = PhoneOutboxSessionCoordinator(identity: identityA, outbox: outbox)
        await coordinator.restore()

        let state = FakeTransportState()
        let token = ObjectIdentifier(state)
        coordinator.bindTransport(
            token: token,
            inReach: { state.inReach },
            boardFresh: { state.boardFresh },
            pairingID: { state.pairingID },
            hasBoard: { false },
            sendAsk: { text, focusedProjectId, key in
                state.sentPayloads.append((text, focusedProjectId, key))
                let next = state.sendOutcomes.removeFirst()
                switch next {
                case .success(let ok):
                    return PhoneAnswer(ok: ok, text: nil)
                case .failure(let error):
                    throw error
                }
            },
            applyOfflineProjects: { state.restoredProjects = $0 },
            clearOfflineState: { state.clearedOffline = true }
        )

        let grant = makeGrant(pairingID: "pair-1")
        await coordinator.handleVerifiedGrant(grant, boardFresh: false, sessionToken: token)
        #expect(coordinator.canQueueOffline)

        // Enqueue 2 asks while offline.
        let ask1 = try await coordinator.enqueue(text: "First global", scope: .allProjects, nowMs: 1_000)
        let ask2 = try await coordinator.enqueue(text: "Second project", scope: .project(id: "project/1"), nowMs: 1_010)

        // Welcome arrives, inReach = true, but boardFresh is still false -> must NOT drain.
        state.inReach = true
        await coordinator.handleVerifiedGrant(grant, boardFresh: false, sessionToken: token)
        #expect(state.sentPayloads.isEmpty)

        // Fresh board arrives -> FIFO drains ask1 (ok) then ask2 (unconfirmed -> uncertain).
        state.boardFresh = true
        await coordinator.handleVerifiedGrant(grant, boardFresh: true, sessionToken: token)
        while coordinator.isDraining {
            try await Task.sleep(for: .milliseconds(10))
        }
        #expect(state.sentPayloads.count == 2)
        #expect(state.sentPayloads[0].key == ask1.id)
        #expect(state.sentPayloads[0].focusedProjectId == nil)
        #expect(state.sentPayloads[1].key == ask2.id)
        #expect(state.sentPayloads[1].focusedProjectId == "project/1")
        #expect(coordinator.pending.count == 1)
        #expect(coordinator.pending[0].id == ask2.id)
        #expect(coordinator.pending[0].status == .uncertain)

        // Reconnect again: uncertain ask2 is NOT auto-retried.
        await coordinator.handleVerifiedGrant(grant, boardFresh: true, sessionToken: token)
        while coordinator.isDraining {
            try await Task.sleep(for: .milliseconds(10))
        }
        #expect(state.sentPayloads.count == 2)

        // Explicit retry sends exact same key and clears ask2 on ok: true.
        try await coordinator.retryUncertain(askID: ask2.id, nowMs: 2_000)
        #expect(state.sentPayloads.count == 3)
        #expect(state.sentPayloads[2].key == ask2.id)
        #expect(state.sentPayloads[2].focusedProjectId == "project/1")
        #expect(coordinator.pending.isEmpty)

        // Offline restart restores project list before any connection.
        let restartedOutbox = PhoneOutbox(store: store)
        let restartedCoord = PhoneOutboxSessionCoordinator(identity: identityA, outbox: restartedOutbox)
        let state2 = FakeTransportState()
        let token2 = ObjectIdentifier(state2)
        restartedCoord.bindTransport(
            token: token2,
            inReach: { false },
            boardFresh: { false },
            pairingID: { state2.pairingID },
            hasBoard: { false },
            sendAsk: { _, _, _ in PhoneAnswer(ok: true, text: nil) },
            applyOfflineProjects: { state2.restoredProjects = $0 },
            clearOfflineState: { state2.clearedOffline = true }
        )
        await restartedCoord.restore()
        #expect(state2.restoredProjects.map(\.id) == ["project/1", "project/2"])

        // Enqueue offline, then downgrade to read-only -> .refused(.revoked), and identity mismatch clears offline state.
        let ask3 = try await restartedCoord.enqueue(text: "Before downgrade", scope: .global, nowMs: 3_000)
        await restartedCoord.handleVerifiedGrant(makeGrant(pairingID: "pair-1", fullAccess: false), boardFresh: true, sessionToken: token2)
        #expect(restartedCoord.pending.first(where: { $0.id == ask3.id })?.status == .refused(.revoked))
        #expect(restartedCoord.offlineReason == .readOnly)

        state2.pairingID = "pair-2"
        await restartedCoord.handleVerifiedGrant(makeGrant(pairingID: "pair-2", fullAccess: true), boardFresh: true, sessionToken: token2)
        #expect(restartedCoord.offlineReason == .identityChanged)
        #expect(state2.clearedOffline)
    }

    @Test func scopeAppropriatePendingCountMatchesVisibleFilter() async throws {
        final class TransportToken {}
        let store = CoordinatorMemoryStore()
        let outbox = PhoneOutbox(store: store)
        let coordinator = PhoneOutboxSessionCoordinator(identity: identityA, outbox: outbox)
        let state = TransportToken()
        let token = ObjectIdentifier(state)
        coordinator.bindTransport(
            token: token,
            inReach: { false },
            boardFresh: { false },
            pairingID: { "pair-1" },
            hasBoard: { false },
            sendAsk: { _, _, _ in PhoneAnswer(ok: true, text: nil) }
        )
        await coordinator.restore()
        await coordinator.handleVerifiedGrant(makeGrant(pairingID: "pair-1", fullAccess: true), boardFresh: true, sessionToken: token)

        _ = try await coordinator.enqueue(text: "all", scope: .allProjects, nowMs: 1_000)
        _ = try await coordinator.enqueue(text: "global", scope: .global, nowMs: 1_001)
        _ = try await coordinator.enqueue(text: "p1", scope: .project(id: "project/1"), nowMs: 1_002)
        _ = try await coordinator.enqueue(text: "p2", scope: .project(id: "project/2"), nowMs: 1_003)

        #expect(coordinator.pendingCount(for: nil) == 4)
        #expect(coordinator.pendingCount(for: "global") == 2)
        #expect(coordinator.pendingCount(for: "project/1") == 1)
        #expect(coordinator.pendingCount(for: "project/2") == 1)
        #expect(coordinator.pendingCount(for: "project/missing") == 0)
    }

    @Test func removedProjectRefusedRecoveryTargetsAllProjectsWithoutTreatingOfflineMissingBoardAsDeletion() async throws {
        final class TransportState: @unchecked Sendable {
            var inReach = true
            var boardFresh = true
            var hasBoard = true
        }
        let store = CoordinatorMemoryStore()
        let outbox = PhoneOutbox(store: store)
        let coordinator = PhoneOutboxSessionCoordinator(identity: identityA, outbox: outbox)
        let state = TransportState()
        let token = ObjectIdentifier(state)
        coordinator.bindTransport(
            token: token,
            inReach: { state.inReach },
            boardFresh: { state.boardFresh },
            pairingID: { "pair-1" },
            hasBoard: { state.hasBoard },
            sendAsk: { _, _, _ in PhoneAnswer(ok: true, text: nil) }
        )
        await coordinator.restore()
        await coordinator.handleVerifiedGrant(makeGrant(pairingID: "pair-1", fullAccess: true), boardFresh: true, sessionToken: token)

        // Go offline and enqueue a project-scoped ask.
        state.inReach = false
        state.boardFresh = false
        state.hasBoard = false
        let askP1 = try await coordinator.enqueue(text: "Fix removed project", scope: .project(id: "project/1"), nowMs: 2_000)
        let askP2 = try await coordinator.enqueue(text: "Fix kept project", scope: .project(id: "project/2"), nowMs: 2_001)

        // Welcome with boardFresh: false and empty projects while downgraded to read-only must NOT treat missing board as project deletion.
        await coordinator.handleVerifiedGrant(
            PhoneOutboxGrant(
                identity: identityA,
                pairingID: "pair-1",
                fullAccess: false,
                capabilities: [PhoneOutboxGrant.workspaceCapability, PhoneOutboxGrant.keyedAsksCapability],
                projects: [],
                contactAtMs: 2_500
            ),
            boardFresh: false,
            sessionToken: token
        )
        let refusedP1Offline = try #require(coordinator.pending.first(where: { $0.id == askP1.id }))
        #expect(refusedP1Offline.status == .refused(.revoked))
        #expect(!coordinator.isProjectVerifiedMissing(for: refusedP1Offline))

        // Reconnect with fresh live board where project/1 disappeared and project/2 remains.
        state.inReach = true
        state.boardFresh = true
        state.hasBoard = true
        await coordinator.handleVerifiedGrant(
            PhoneOutboxGrant(
                identity: identityA,
                pairingID: "pair-1",
                fullAccess: false,
                capabilities: [PhoneOutboxGrant.workspaceCapability, PhoneOutboxGrant.keyedAsksCapability],
                projects: [PhoneOutboxProject(id: "project/2", key: "PRJ2", name: "Observatory")!],
                contactAtMs: 3_000
            ),
            boardFresh: true,
            sessionToken: token
        )
        let refusedP1Live = try #require(coordinator.pending.first(where: { $0.id == askP1.id }))
        let refusedP2Live = try #require(coordinator.pending.first(where: { $0.id == askP2.id }))
        #expect(coordinator.isProjectVerifiedMissing(for: refusedP1Live))
        #expect(!coordinator.isProjectVerifiedMissing(for: refusedP2Live))

        let resolvedMissing = try await coordinator.recoverRefusedAskToDraft(askID: askP1.id)
        #expect(resolvedMissing.targetProjectID == nil)
        #expect(resolvedMissing.redirectedToAllProjects)
        #expect(resolvedMissing.text == "Fix removed project")
        // Pending refusal remains until explicit Discard.
        #expect(coordinator.pending.contains(where: { $0.id == askP1.id }))

        let resolvedKept = try await coordinator.recoverRefusedAskToDraft(askID: askP2.id)
        #expect(resolvedKept.targetProjectID == "project/2")
        #expect(!resolvedKept.redirectedToAllProjects)
    }

    @Test func normalRefusedRecoveryPreservesGlobalVsAllProjectsDistinctionAndPurgeBlocksLateCalls() async throws {
        final class TransportToken {}
        let store = CoordinatorMemoryStore()
        let outbox = PhoneOutbox(store: store)
        let coordinator = PhoneOutboxSessionCoordinator(identity: identityA, outbox: outbox)
        let state = TransportToken()
        let token = ObjectIdentifier(state)
        coordinator.bindTransport(
            token: token,
            inReach: { false },
            boardFresh: { false },
            pairingID: { "pair-1" },
            hasBoard: { false },
            sendAsk: { _, _, _ in PhoneAnswer(ok: true, text: nil) }
        )
        await coordinator.restore()
        await coordinator.handleVerifiedGrant(makeGrant(pairingID: "pair-1", fullAccess: true), boardFresh: true, sessionToken: token)

        let askAll = try await coordinator.enqueue(text: "From all", scope: .allProjects, nowMs: 1_000)
        let askGlobal = try await coordinator.enqueue(text: "From global", scope: .global, nowMs: 1_001)
        await coordinator.handleVerifiedGrant(makeGrant(pairingID: "pair-1", fullAccess: false), boardFresh: true, sessionToken: token)

        let recoveredAll = try await coordinator.recoverRefusedAskToDraft(askID: askAll.id)
        #expect(recoveredAll.targetProjectID == nil)
        #expect(!recoveredAll.redirectedToAllProjects)

        let recoveredGlobal = try await coordinator.recoverRefusedAskToDraft(askID: askGlobal.id)
        #expect(recoveredGlobal.targetProjectID == "global")
        #expect(!recoveredGlobal.redirectedToAllProjects)

        await coordinator.purge()
        #expect(coordinator.isPurged)
        #expect(coordinator.pending.isEmpty)

        await #expect(throws: PhoneOutboxError.purged) {
            _ = try await coordinator.recoverRefusedAskToDraft(askID: askAll.id)
        }
        await #expect(throws: PhoneOutboxError.purged) {
            try await coordinator.discard(askID: askAll.id)
        }
        await #expect(throws: PhoneOutboxError.purged) {
            _ = try await coordinator.enqueue(text: "late", scope: .global, nowMs: 2_000)
        }
    }

    @Test func lateDrainDeferDoesNotClearReplacementDrainAndPurgeDuringHeldSaveNeverSends() async throws {
        final class BlockingStore: PhoneOutboxBackingStore, @unchecked Sendable {
            private let condition = NSCondition()
            private var data: Data?
            private var holdPredicate: (@Sendable (Data) -> Bool)?
            private var holding = false
            private var released = true

            func load() throws -> Data? { condition.withLock { data } }
            func save(_ data: Data) throws {
                condition.lock()
                defer { condition.unlock() }
                if let holdPredicate, holdPredicate(data) {
                    self.holdPredicate = nil
                    holding = true
                    let deadline = Date().addingTimeInterval(10)
                    while !released, condition.wait(until: deadline) {}
                    holding = false
                }
                self.data = data
            }
            func erase() throws { condition.withLock { data = nil } }
            func hold(when predicate: @escaping @Sendable (Data) -> Bool) {
                condition.withLock {
                    holdPredicate = predicate
                    released = false
                }
            }
            var isHolding: Bool { condition.withLock { holding } }
            func release() {
                condition.withLock {
                    holdPredicate = nil
                    released = true
                    condition.broadcast()
                }
            }
        }

        final class TokenBox {}
        let store = BlockingStore()
        defer { store.release() }
        let outbox = PhoneOutbox(store: store)
        let coordinator = PhoneOutboxSessionCoordinator(identity: identityA, outbox: outbox)
        let t1 = TokenBox()
        let t2 = TokenBox()
        var t1BoardFresh = false
        var sends: [String] = []
        let firstSendStarted = AsyncStream<Void>.makeStream()
        let releaseSecondSend = AsyncStream<Void>.makeStream()
        defer { releaseSecondSend.continuation.finish() }

        coordinator.bindTransport(
            token: ObjectIdentifier(t1),
            inReach: { true },
            boardFresh: { t1BoardFresh },
            pairingID: { "pair-1" },
            hasBoard: { true },
            sendAsk: { _, _, key in
                sends.append("t1:\(key)")
                return PhoneAnswer(ok: true, text: nil)
            }
        )
        await coordinator.restore()
        await coordinator.handleVerifiedGrant(makeGrant(), boardFresh: false, sessionToken: ObjectIdentifier(t1))
        _ = try await coordinator.enqueue(text: "first", scope: .global, nowMs: 1_000)
        let ask2 = try await coordinator.enqueue(text: "second", scope: .global, nowMs: 1_001)

        // Hold drain 1's beginNextSend save, then unbind and start drain 2 on replacement transport.
        store.hold { data in
            String(data: data, encoding: .utf8)?.contains("\"uncertain\"") == true
        }
        t1BoardFresh = true
        await coordinator.handleVerifiedGrant(makeGrant(), boardFresh: true, sessionToken: ObjectIdentifier(t1))
        let firstHeld = await poll { store.isHolding }
        try #require(firstHeld, "drain 1 never reached its held save")

        coordinator.unbind()
        coordinator.bindTransport(
            token: ObjectIdentifier(t2),
            inReach: { true },
            boardFresh: { true },
            pairingID: { "pair-1" },
            hasBoard: { true },
            sendAsk: { _, _, key in
                sends.append("t2:\(key)")
                firstSendStarted.continuation.yield()
                for await _ in releaseSecondSend.stream { break }
                return PhoneAnswer(ok: true, text: nil)
            }
        )
        let reconnect = Task { @MainActor in
            await coordinator.handleVerifiedGrant(makeGrant(), boardFresh: true, sessionToken: ObjectIdentifier(t2))
        }
        // Release drain 1's held save; drain 1 aborts while drain 2 picks up ask2.
        store.release()
        await reconnect.value
        let secondStarted = await poll { !sends.isEmpty }
        try #require(secondStarted, "drain 2 never sent")
        #expect(coordinator.isDraining)
        releaseSecondSend.continuation.yield()
        releaseSecondSend.continuation.finish()
        let secondDrained = await poll { !coordinator.isDraining }
        try #require(secondDrained, "drain 2 never finished")
        #expect(sends == ["t2:\(ask2.id)"])

        // Purge during held save never sends and clears active dispatch.
        let store2 = BlockingStore()
        defer { store2.release() }
        let outbox2 = PhoneOutbox(store: store2)
        let coord2 = PhoneOutboxSessionCoordinator(identity: identityA, outbox: outbox2)
        let t3 = TokenBox()
        var t3BoardFresh = false
        var purgedSends = 0
        coord2.bindTransport(
            token: ObjectIdentifier(t3),
            inReach: { true },
            boardFresh: { t3BoardFresh },
            pairingID: { "pair-1" },
            hasBoard: { true },
            sendAsk: { _, _, _ in
                purgedSends += 1
                return PhoneAnswer(ok: true, text: nil)
            }
        )
        await coord2.restore()
        await coord2.handleVerifiedGrant(makeGrant(), boardFresh: false, sessionToken: ObjectIdentifier(t3))
        _ = try await coord2.enqueue(text: "before purge", scope: .global, nowMs: 2_000)
        store2.hold { data in
            String(data: data, encoding: .utf8)?.contains("\"uncertain\"") == true
        }
        t3BoardFresh = true
        await coord2.handleVerifiedGrant(makeGrant(), boardFresh: true, sessionToken: ObjectIdentifier(t3))
        let purgeHeld = await poll { store2.isHolding }
        try #require(purgeHeld, "drain never reached its held save before purge")
        let purgeTask = Task { @MainActor in await coord2.purge() }
        store2.release()
        await purgeTask.value
        #expect(coord2.isPurged)
        #expect(purgedSends == 0)
    }

    @Test func lateGrantCannotReplaceNewerGrantAndEnqueueAfterConnectivityDrains() async throws {
        final class DelayedGrantStore: PhoneOutboxBackingStore, @unchecked Sendable {
            private let condition = NSCondition()
            private var data: Data?
            private var holdSaves = false
            private var holding = false
            private var released = true

            func load() throws -> Data? { condition.withLock { data } }
            func save(_ data: Data) throws {
                condition.lock()
                defer { condition.unlock() }
                if holdSaves {
                    holdSaves = false
                    holding = true
                    let deadline = Date().addingTimeInterval(10)
                    while !released, condition.wait(until: deadline) {}
                    holding = false
                }
                self.data = data
            }
            func erase() throws { condition.withLock { data = nil } }
            func holdNextSave() {
                condition.withLock {
                    holdSaves = true
                    released = false
                }
            }
            var isHolding: Bool { condition.withLock { holding } }
            func release() {
                condition.withLock {
                    holdSaves = false
                    released = true
                    condition.broadcast()
                }
            }
        }

        final class TransportState {
            var inReach = false
            var boardFresh = false
            var sentKeys: [String] = []
        }

        let store = DelayedGrantStore()
        defer { store.release() }
        let outbox = PhoneOutbox(store: store)
        let coordinator = PhoneOutboxSessionCoordinator(identity: identityA, outbox: outbox)
        let state = TransportState()
        let token = ObjectIdentifier(state)
        coordinator.bindTransport(
            token: token,
            inReach: { state.inReach },
            boardFresh: { state.boardFresh },
            pairingID: { "pair-1" },
            hasBoard: { true },
            sendAsk: { _, _, key in
                state.sentKeys.append(key)
                return PhoneAnswer(ok: true, text: nil)
            }
        )
        await coordinator.restore()

        // Hold first grant save (fullAccess: true), then apply newer grant (fullAccess: false).
        store.holdNextSave()
        let staleGrant = Task { @MainActor in
            await coordinator.handleVerifiedGrant(makeGrant(fullAccess: true), boardFresh: false, sessionToken: token)
        }
        let staleHeld = await poll { store.isHolding }
        try #require(staleHeld, "stale grant never reached its held save")
        let newerGrant = Task { @MainActor in
            await coordinator.handleVerifiedGrant(makeGrant(fullAccess: false), boardFresh: true, sessionToken: token)
        }
        store.release()
        await staleGrant.value
        await newerGrant.value
        #expect(coordinator.offlineReason == .readOnly)
        #expect(!coordinator.canQueueOffline)

        // Restore fullAccess, then hold enqueue save while connectivity returns.
        await coordinator.handleVerifiedGrant(makeGrant(fullAccess: true), boardFresh: false, sessionToken: token)
        store.holdNextSave()
        let enqueueTask = Task { @MainActor in
            try await coordinator.enqueue(text: "queued during reconnect", scope: .global, nowMs: 5_000)
        }
        let enqueueHeld = await poll { store.isHolding }
        try #require(enqueueHeld, "enqueue never reached its held save")
        state.inReach = true
        state.boardFresh = true
        let reconnectGrant = Task { @MainActor in
            await coordinator.handleVerifiedGrant(makeGrant(fullAccess: true), boardFresh: true, sessionToken: token)
        }
        store.release()
        await reconnectGrant.value
        let ask = try await enqueueTask.value
        let drained = await poll { !coordinator.isDraining }
        try #require(drained, "reconnect drain never finished")
        #expect(state.sentKeys == [ask.id])
        #expect(coordinator.pending.isEmpty)
    }
}

#if os(macOS) && DEBUG
import PhoneTestIdentity

@Suite(.timeLimit(.minutes(1)))
@MainActor
struct PhoneOutboxSessionIntegrationTests {
    private final class FakeSocket: PhoneSocket, @unchecked Sendable {
        private let lock = NSLock()
        private var inbound: [String] = []
        private var reader: CheckedContinuation<URLSessionWebSocketTask.Message, Error>?
        private var ended = false
        private var code: URLSessionWebSocketTask.CloseCode = .invalid
        @MainActor var onHello: (@MainActor (_ socket: FakeSocket) -> Void)?
        @MainActor var onInvoke: (@MainActor (_ id: Int, _ channel: String, _ args: [Any], _ socket: FakeSocket) -> Void)?

        func send(_ message: URLSessionWebSocketTask.Message) async throws {
            guard !lock.withLock({ ended }) else { throw URLError(.networkConnectionLost) }
            guard case .string(let text) = message,
                  let frame = try? JSONSerialization.jsonObject(with: Data(text.utf8)) as? [String: Any] else { return }
            if frame["t"] as? String == "hello" {
                await MainActor.run { self.onHello?(self) }
            } else if frame["t"] as? String == "invoke",
                      let id = frame["id"] as? Int,
                      let channel = frame["channel"] as? String {
                await MainActor.run {
                    guard let decoded = try? JSONSerialization.jsonObject(with: Data(text.utf8)) as? [String: Any] else { return }
                    self.onInvoke?(id, channel, decoded["args"] as? [Any] ?? [], self)
                }
            }
        }

        func receive() async throws -> URLSessionWebSocketTask.Message {
            try await withCheckedThrowingContinuation { continuation in
                lock.lock()
                if ended { lock.unlock(); continuation.resume(throwing: URLError(.networkConnectionLost)); return }
                if !inbound.isEmpty {
                    let text = inbound.removeFirst(); lock.unlock()
                    continuation.resume(returning: .string(text)); return
                }
                reader = continuation
                lock.unlock()
            }
        }

        func deliver(_ frame: [String: Any]) {
            guard let data = try? JSONSerialization.data(withJSONObject: frame),
                  let text = String(data: data, encoding: .utf8) else { return }
            lock.lock()
            guard !ended else { lock.unlock(); return }
            if let waiting = reader {
                reader = nil; lock.unlock()
                waiting.resume(returning: .string(text))
            } else {
                inbound.append(text); lock.unlock()
            }
        }

        func close(code: URLSessionWebSocketTask.CloseCode) {
            lock.lock()
            self.code = code
            ended = true
            let waiting = reader; reader = nil; inbound = []
            lock.unlock()
            waiting?.resume(throwing: URLError(.networkConnectionLost))
        }

        func sendPing(pongReceiveHandler: @escaping @Sendable (Error?) -> Void) {
            let isEnded = lock.withLock { ended }
            pongReceiveHandler(isEnded ? URLError(.networkConnectionLost) : nil)
        }

        func cancel(with closeCode: URLSessionWebSocketTask.CloseCode, reason: Data?) {
            close(code: closeCode)
        }

        var closeCode: URLSessionWebSocketTask.CloseCode {
            lock.withLock { code }
        }
    }

    private func waitUntil(timeout: Duration = .seconds(5), _ condition: @MainActor () -> Bool) async throws {
        let deadline = ContinuousClock.now + timeout
        while !condition() {
            if ContinuousClock.now >= deadline {
                Issue.record("Timed out waiting for condition")
                return
            }
            try await Task.sleep(for: .milliseconds(20))
        }
    }

    @Test func delayedBoardBlocksDrainAndFifoDrainsWithOmittedGlobalFocus() async throws {
        let phone = try ScratchPhone.identity()
        let phonePin = try #require(PhoneIdentity.pin(of: phone.certificate))
        let hostPin = "host-drain-\(UUID().uuidString)"
        let identity = try #require(PhoneOutboxIdentity(hostPin: hostPin, phonePin: phonePin))
        let store = CoordinatorMemoryStore()
        let outbox = PhoneOutbox(store: store)
        let grant = PhoneOutboxGrant(
            identity: identity,
            pairingID: "pair-1",
            fullAccess: true,
            capabilities: [PhoneWorkspaceContract.orbistWorkspace, PhoneWorkspaceContract.orbistKeyedAsks],
            projects: [
                PhoneOutboxProject(id: "project/1", key: "PRJ1", name: "Moonrise")!,
                PhoneOutboxProject(id: "project/2", key: "PRJ2", name: "Observatory")!,
            ],
            contactAtMs: 1_000
        )
        _ = try await outbox.restore()
        _ = try await outbox.recordVerifiedSession(grant)

        let coordinator = PhoneOutboxSessionCoordinator(identity: identity, outbox: outbox)
        await coordinator.restore()
        let ask1 = try await coordinator.enqueue(text: "Global ask", scope: .allProjects, nowMs: 1_000)
        let ask2 = try await coordinator.enqueue(text: "Project ask", scope: .project(id: "project/1"), nowMs: 1_010)

        let mac = JoinedMac(addresses: ["127.0.0.1:9999"], pin: hostPin, deviceID: "dev-1", name: "Fake Mac")
        let session = ReadOnlySession(mac: mac, phone: phone, testSocketProvider: nil)
        coordinator.bind(session: session)
        defer { session.stop(); coordinator.unbind() }

        var pendingBoardReply: (id: Int, socket: FakeSocket)?
        var converseCalls: [[String: Any]] = []
        let socket = FakeSocket()
        socket.onHello = { sock in
            sock.deliver([
                "t": "welcome",
                "epoch": "e1",
                "seq": 1,
                "catchUp": "reload",
                "access": "full",
                "protocolVersion": PhoneContract.version,
                "name": "Fake Mac",
                "changes": [PhoneWorkspaceContract.orbistWorkspace, PhoneWorkspaceContract.orbistKeyedAsks],
                "orbistPairingId": "pair-1",
            ])
        }
        socket.onInvoke = { id, channel, args, sock in
            switch channel {
            case PhoneRequest.board.rawValue:
                pendingBoardReply = (id, sock)
            case PhoneRequest.firstRun.rawValue:
                sock.deliver(["t": "result", "id": id, "ok": true, "value": ["gateOpen": false, "welcomedAt": NSNull(), "firstTurnAt": 1]])
            case PhoneRequest.lastTurn.rawValue:
                sock.deliver(["t": "result", "id": id, "ok": true, "value": NSNull()])
            case PhoneRequest.conversationState.rawValue:
                sock.deliver(["t": "result", "id": id, "ok": true, "value": ["busy": false]])
            case PhoneRequest.conversation.rawValue:
                sock.deliver(["t": "result", "id": id, "ok": true, "value": ["rounds": [], "more": false]])
            case PhoneRequest.converse.rawValue:
                if let payload = args.first as? [String: Any] {
                    converseCalls.append(payload)
                }
                sock.deliver(["t": "result", "id": id, "ok": true, "value": ["ok": true]])
            default:
                sock.deliver(["t": "result", "id": id, "ok": true, "value": []])
            }
        }
        session.testSocketProvider = { socket }
        session.start()

        // Wait until in-reach with board still delayed: must NOT drain yet.
        try await waitUntil { session.contact == "in-reach" && pendingBoardReply != nil }
        #expect(converseCalls.isEmpty)
        #expect(coordinator.pending.count == 2)

        // Deliver fresh board: FIFO drain must run once.
        let boardReq = try #require(pendingBoardReply)
        boardReq.socket.deliver([
            "t": "result",
            "id": boardReq.id,
            "ok": true,
            "value": [
                "seq": 1,
                "tasks": [],
                "projects": [
                    ["id": "project/1", "key": "PRJ1", "name": "Moonrise", "archived": false],
                    ["id": "project/2", "key": "PRJ2", "name": "Observatory", "archived": false],
                ],
            ],
        ])

        try await waitUntil { converseCalls.count == 2 && coordinator.pending.isEmpty }
        #expect(converseCalls[0]["key"] as? String == ask1.id)
        #expect(converseCalls[0]["focusedProjectId"] == nil)
        #expect(converseCalls[1]["key"] as? String == ask2.id)
        #expect(converseCalls[1]["focusedProjectId"] as? String == "project/1")
    }

    @Test func offlineRestartRehydratesProjectsAndFocusBeforeConnection() async throws {
        let phone = try ScratchPhone.identity()
        let phonePin = try #require(PhoneIdentity.pin(of: phone.certificate))
        let hostPin = "host-offline-\(UUID().uuidString)"
        PhoneProjectFocus.save("project/1", computer: hostPin)
        defer { PhoneProjectFocus.save(nil, computer: hostPin) }

        let identity = try #require(PhoneOutboxIdentity(hostPin: hostPin, phonePin: phonePin))
        let store = CoordinatorMemoryStore()
        let outbox1 = PhoneOutbox(store: store)
        _ = try await outbox1.restore()
        _ = try await outbox1.recordVerifiedSession(PhoneOutboxGrant(
            identity: identity,
            pairingID: "pair-offline",
            fullAccess: true,
            capabilities: [PhoneWorkspaceContract.orbistWorkspace, PhoneWorkspaceContract.orbistKeyedAsks],
            projects: [
                PhoneOutboxProject(id: "project/1", key: "PRJ1", name: "Moonrise")!,
                PhoneOutboxProject(id: "project/2", key: "PRJ2", name: "Observatory")!,
            ],
            contactAtMs: 1_000
        ))

        // Simulate process restart while offline.
        let outbox2 = PhoneOutbox(store: store)
        let coordinator = PhoneOutboxSessionCoordinator(identity: identity, outbox: outbox2)
        let mac = JoinedMac(addresses: ["127.0.0.1:9999"], pin: hostPin, deviceID: "dev-1", name: "Offline Mac")
        let session = ReadOnlySession(mac: mac, phone: phone, testSocketProvider: nil)
        coordinator.bind(session: session)
        await coordinator.restore()

        #expect(session.projectFilterShown)
        #expect(session.projectPills.projects.map(\.id) == ["project/1", "project/2"])
        #expect(session.projectFocus == "project/1")
        #expect(session.conversationFocus == "project/1")
        coordinator.unbind()
    }
}
#endif
