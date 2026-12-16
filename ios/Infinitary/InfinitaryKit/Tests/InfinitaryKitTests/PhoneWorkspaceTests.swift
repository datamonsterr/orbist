import Foundation
import Testing
@testable import InfinitaryKit

struct PhoneWorkspaceTests {
    @Test func welcomeRequiresExplicitCapabilitiesAndNonEmptyPairingId() {
        // Never infer orbist-workspace-v1 or orbist-keyed-asks-v1 from protocolVersion major alone.
        let legacyFrame: [String: Any] = [
            "t": "welcome",
            "protocolVersion": "17.0.0",
            "changes": ["card-drafts"],
            "orbistPairingId": "",
        ]
        let legacy = PhoneWorkspaceWelcome.read(from: legacyFrame)
        #expect(!legacy.hasOrbistWorkspace)
        #expect(!legacy.hasOrbistKeyedAsks)
        #expect(legacy.orbistPairingId == nil)

        let coordinatorFrame: [String: Any] = [
            "t": "welcome",
            "protocolVersion": "16.0.0",
            "changes": [PhoneWorkspaceContract.orbistWorkspace],
            "laterChanges": [PhoneWorkspaceContract.orbistKeyedAsks],
            "orbistPairingId": "pair-abc-123",
        ]
        let coordinator = PhoneWorkspaceWelcome.read(from: coordinatorFrame)
        #expect(coordinator.hasOrbistWorkspace)
        #expect(coordinator.hasOrbistKeyedAsks)
        #expect(coordinator.orbistPairingId == "pair-abc-123")
    }

    @Test func scopedQueryOmitsNilFocusAndPreservesExplicitGlobalAndProject() {
        #expect(PhoneScopedQuery.args(projectId: nil).isEmpty)
        let globalArgs = PhoneScopedQuery.args(projectId: "global")
        #expect(globalArgs.count == 1)
        #expect(globalArgs[0]["projectId"] as? String == "global")
        let projectArgs = PhoneScopedQuery.args(projectId: "project/42")
        #expect(projectArgs.count == 1)
        #expect(projectArgs[0]["projectId"] as? String == "project/42")
    }

    @Test func filterAcceptsEmptyCoordinatorProjectsOnlyWhenEnabled() throws {
        let json = """
        {
          "seq": 1,
          "tasks": [],
          "projects": [
            { "id": "global", "key": "GLB", "name": "Global", "archived": false },
            { "id": "project/1", "key": "OBS", "name": "Observatory", "archived": false },
            { "id": "project/2", "key": "OLD", "name": "Old", "archived": true }
          ]
        }
        """
        let board = try JSONDecoder().decode(PhoneBoard.self, from: Data(json.utf8))
        let legacyPills = PhoneProjectFocus.pills(board, includeEmpty: false)
        #expect(legacyPills.projects.isEmpty)
        #expect(!legacyPills.shown)

        let coordinatorPills = PhoneProjectFocus.pills(board, includeEmpty: true)
        #expect(coordinatorPills.projects.map(\.id) == ["global", "project/1"])
        #expect(coordinatorPills.shown)
    }

    @Test func scopedIntentsDoNotLeakPendingSendAcrossScopes() {
        var ledger = PhoneIntentLedger()
        ledger.add(.send(text: "In project 1", before: nil), scope: "project/1")
        let turnInOne = PhoneIntentFold.lastTurn(nil, ledger.intents, scope: "project/1", scoped: true)
        #expect(turnInOne?.you == "In project 1")
        let turnInTwo = PhoneIntentFold.lastTurn(nil, ledger.intents, scope: "project/2", scoped: true)
        #expect(turnInTwo == nil)
        let turnInAll = PhoneIntentFold.lastTurn(nil, ledger.intents, scope: nil, scoped: true)
        #expect(turnInAll == nil)
    }

    @Test func sessionConversationCacheIsolatesScopesAndClears() throws {
        let roundJSON = """
        { "id": "r1", "at": 1000, "kind": "message", "you": "Hello in Observatory" }
        """
        let round = try JSONDecoder().decode(PhoneConversationRound.self, from: Data(roundJSON.utf8))
        var cache = PhoneConversationCache()
        cache.store(
            PhoneConversationCache.Entry(rounds: [round], more: true, read: true, partial: false, readAt: nil),
            for: "project/1"
        )
        #expect(cache.entry(for: "project/1")?.rounds.map(\.id) == ["r1"])
        #expect(cache.entry(for: "project/1")?.more == true)
        #expect(cache.entry(for: nil) == nil)
        #expect(cache.entry(for: "global") == nil)

        cache.clear()
        #expect(cache.entry(for: "project/1") == nil)
    }

    @Test func conversationSearchIgnoresBlankCaseAndWithdrawnHiddenText() throws {
        let json = """
        [
          { "id": "r4", "at": 4000, "kind": "message", "you": "Secret withdrawn words", "takenBack": true, "replaces": "Hidden replaced text" },
          { "id": "r3", "at": 3000, "kind": "message", "you": "Withdrawn reply hidden", "reply": { "text": "Secret unread reply", "withdrawn": true } },
          { "id": "r2", "at": 2000, "kind": "reply", "label": "Approve", "you": "Looks good", "card": { "id": "c1", "title": "Deploy Observatory", "presentation": "decision" }, "answer": { "who": "firstmate", "text": "Ready to ship", "at": 2100 } },
          { "id": "r1", "at": 1000, "kind": "message", "you": "Raw file preview hidden", "words": "Check sensor logs", "reply": { "text": "Logs look clean", "eligibility": "completed" } }
        ]
        """
        let rounds = try JSONDecoder().decode([PhoneConversationRound].self, from: Data(json.utf8))

        // Blank query matches all rounds in original chronological order.
        #expect(PhoneConversation.matchingRounds(rounds, query: "   \n ").map(\.id) == ["r4", "r3", "r2", "r1"])
        #expect(PhoneConversation.matchCount(rounds, query: "") == 4)

        // Case-insensitive match on visible words, replies, card titles, and answers.
        #expect(PhoneConversation.matchingRounds(rounds, query: "OBSERVATORY").map(\.id) == ["r2"])
        #expect(PhoneConversation.matchingRounds(rounds, query: "ready to ship").map(\.id) == ["r2"])
        #expect(PhoneConversation.matchingRounds(rounds, query: "logs look CLEAN").map(\.id) == ["r1"])
        #expect(PhoneConversation.matchCount(rounds, query: "sensor") == 1)

        // Never match withdrawn or hidden text.
        #expect(PhoneConversation.matchingRounds(rounds, query: "Secret withdrawn").isEmpty)
        #expect(PhoneConversation.matchingRounds(rounds, query: "Hidden replaced").isEmpty)
        #expect(PhoneConversation.matchingRounds(rounds, query: "Secret unread").isEmpty)
        #expect(PhoneConversation.matchingRounds(rounds, query: "Raw file preview").isEmpty)
    }

    @Test func prioritizedWaitingPutsActionCardsBeforeNotesAndRespectsFocus() throws {
        let boardJSON = """
        {
          "seq": 1,
          "tasks": [
            { "id": "t1", "key": "OBS-1", "projectId": "project/1", "kind": "work", "title": "Obs", "status": "active", "activity": "idle", "blockedBy": [], "createdAt": 1, "updatedAt": 1 },
            { "id": "t2", "key": "GDN-1", "projectId": "project/2", "kind": "work", "title": "Gdn", "status": "active", "activity": "idle", "blockedBy": [], "createdAt": 1, "updatedAt": 1 }
          ],
          "projects": [
            { "id": "project/1", "key": "OBS", "name": "Observatory", "archived": false },
            { "id": "project/2", "key": "GDN", "name": "Garden", "archived": false }
          ]
        }
        """
        let board = try JSONDecoder().decode(PhoneBoard.self, from: Data(boardJSON.utf8))
        let noteCard = try PhoneCard(.object([
            "id": .string("c-note"), "author": .string("crewmate"), "taskId": .string("t1"),
            "createdAt": .number(5000), "title": .string("Newer note"), "body": .string("<p>hi</p>"), "actions": .array([])
        ]))
        let decisionCard = try PhoneCard(.object([
            "id": .string("c-dec"), "author": .string("firstmate"), "taskId": .string("t1"),
            "createdAt": .number(2000), "title": .string("Older decision"), "body": .string("<p>pick</p>"),
            "actions": .array([.object(["id": .string("yes"), "label": .string("Yes")])])
        ]))
        let otherProjectCard = try PhoneCard(.object([
            "id": .string("c-other"), "author": .string("firstmate"), "taskId": .string("t2"),
            "createdAt": .number(9000), "title": .string("Other project"), "body": .string("<p>other</p>"),
            "actions": .array([.object(["id": .string("ok"), "label": .string("OK")])])
        ]))

        let focused = PhoneConversation.prioritizedWaiting([noteCard, decisionCard, otherProjectCard], focus: "project/1", board: board)
        #expect(focused.map(\.id) == ["c-dec", "c-note"])
    }

    @Test func welcomeRejectsWhitespaceAndMalformedPairingIds() {
        for bad in ["", "   ", "\n\t", " pair-1", "pair-1 ", "pair 1", "pair\u{0000}1"] {
            let frame: [String: Any] = [
                "t": "welcome",
                "changes": [PhoneWorkspaceContract.orbistWorkspace],
                "orbistPairingId": bad,
            ]
            #expect(PhoneWorkspaceWelcome.read(from: frame).orbistPairingId == nil)
        }
        let nonString: [String: Any] = [
            "t": "welcome",
            "changes": [PhoneWorkspaceContract.orbistWorkspace],
            "orbistPairingId": 12345,
        ]
        #expect(PhoneWorkspaceWelcome.read(from: nonString).orbistPairingId == nil)
    }

    @Test func conversePayloadUsesImagesWireKeyAndOmitsNullOrEmptyFocus() {
        let img: [String: Any] = ["data": "abc", "mimeType": "image/png"]
        let payload = PhoneScopedQuery.conversePayload(
            text: "Look at Observatory",
            focusedProjectId: "project/1",
            key: "ask-1",
            replaces: "ask-0",
            images: [img]
        )
        #expect(payload["text"] as? String == "Look at Observatory")
        #expect(payload["focusedProjectId"] as? String == "project/1")
        #expect(payload["key"] as? String == "ask-1")
        #expect(payload["replaces"] as? String == "ask-0")
        #expect((payload["images"] as? [[String: Any]])?.count == 1)
        #expect(payload["pictures"] == nil)

        let globalPayload = PhoneScopedQuery.conversePayload(text: "Hello", focusedProjectId: nil)
        #expect(globalPayload["focusedProjectId"] == nil)
        #expect(globalPayload["images"] == nil)
    }

    @Test func sampleProjectFocusNeverReadsOrWritesUserDefaults() throws {
        let suite = "PhoneWorkspaceTests.sample.\(UUID().uuidString)"
        let defaults = try #require(UserDefaults(suiteName: suite))
        defer { defaults.removePersistentDomain(forName: suite) }

        defaults.set("p-observatory", forKey: PhoneProjectFocus.savedKey + "sample")
        #expect(PhoneProjectFocus.saved(computer: "sample", in: defaults) == nil)
        PhoneProjectFocus.save("p-observatory", computer: "sample", in: defaults)
        #expect(defaults.string(forKey: PhoneProjectFocus.savedKey + "sample") == "p-observatory")

        PhoneProjectFocus.save("p-observatory", computer: "pin-real", in: defaults)
        #expect(PhoneProjectFocus.saved(computer: "pin-real", in: defaults) == "p-observatory")
    }

    @Test func workspaceEventAndPreBoardDeferralPolicy() {
        // Defer scoped reads before board only when workspace-v1 is active and a saved focus exists.
        #expect(PhoneWorkspaceEventPolicy.shouldDeferScopedRead(
            homeSupportsWorkspace: true, boardLoaded: false, savedProjectFocus: "p-1", channel: PhoneRequest.lastTurn.rawValue
        ))
        #expect(PhoneWorkspaceEventPolicy.shouldDeferScopedRead(
            homeSupportsWorkspace: true, boardLoaded: false, savedProjectFocus: "p-1", channel: PhoneRequest.conversationState.rawValue
        ))
        #expect(!PhoneWorkspaceEventPolicy.shouldDeferScopedRead(
            homeSupportsWorkspace: true, boardLoaded: false, savedProjectFocus: "p-1", channel: PhoneRequest.board.rawValue
        ))
        #expect(!PhoneWorkspaceEventPolicy.shouldDeferScopedRead(
            homeSupportsWorkspace: true, boardLoaded: false, savedProjectFocus: nil, channel: PhoneRequest.lastTurn.rawValue
        ))
        #expect(!PhoneWorkspaceEventPolicy.shouldDeferScopedRead(
            homeSupportsWorkspace: false, boardLoaded: false, savedProjectFocus: "p-1", channel: PhoneRequest.lastTurn.rawValue
        ))
        #expect(!PhoneWorkspaceEventPolicy.shouldDeferScopedRead(
            homeSupportsWorkspace: true, boardLoaded: true, savedProjectFocus: "p-1", channel: PhoneRequest.lastTurn.rawValue
        ))

        // Nil focus (All projects) must refresh on scoped user_turn / firstmate_reply / task events.
        #expect(PhoneWorkspaceEventPolicy.shouldRefreshOnConversationEvent(focus: nil, eventProjectId: "project/1"))
        #expect(PhoneWorkspaceEventPolicy.shouldRefreshOnConversationEvent(focus: nil, eventProjectId: "global"))
        #expect(PhoneWorkspaceEventPolicy.shouldRefreshOnConversationEvent(focus: nil, eventProjectId: nil))
        #expect(PhoneWorkspaceEventPolicy.shouldRefreshOnConversationEvent(focus: "project/1", eventProjectId: "project/1"))
        #expect(PhoneWorkspaceEventPolicy.shouldRefreshOnConversationEvent(focus: "project/1", eventProjectId: nil))
        #expect(!PhoneWorkspaceEventPolicy.shouldRefreshOnConversationEvent(focus: "project/1", eventProjectId: "project/2"))
        #expect(!PhoneWorkspaceEventPolicy.shouldRefreshOnConversationEvent(focus: "project/1", eventProjectId: "global"))

        // Scoped idle on nil focus must re-read aggregate state; scoped busy on wrong focus must not supersede.
        #expect(PhoneWorkspaceEventPolicy.firstmateState(focus: nil, eventProjectId: "project/1", busy: false) == .refreshAggregateState)
        #expect(PhoneWorkspaceEventPolicy.firstmateState(focus: nil, eventProjectId: "project/1", busy: true) == .apply(busy: true, supersedePending: true))
        #expect(PhoneWorkspaceEventPolicy.firstmateState(focus: nil, eventProjectId: nil, busy: false) == .apply(busy: false, supersedePending: true))
        #expect(PhoneWorkspaceEventPolicy.firstmateState(focus: "project/1", eventProjectId: "project/2", busy: true) == .ignore)
        #expect(PhoneWorkspaceEventPolicy.firstmateState(focus: "project/1", eventProjectId: nil, busy: false) == .ignore)
        #expect(PhoneWorkspaceEventPolicy.firstmateState(focus: "project/1", eventProjectId: "project/1", busy: false) == .apply(busy: false, supersedePending: true))
    }

    @Test func preBoardAskDoesNotSilentlyWidenWhenFocusSaved() {
        #expect(PhoneWorkspaceEventPolicy.shouldDeferPreBoardAsk(
            homeSupportsWorkspace: true, boardLoaded: false, savedProjectFocus: "project/1",
            channel: PhoneRequest.converse.rawValue, focusedOrProjectId: nil
        ))
        #expect(PhoneWorkspaceEventPolicy.shouldDeferPreBoardAsk(
            homeSupportsWorkspace: true, boardLoaded: false, savedProjectFocus: "project/1",
            channel: PhoneRequest.conversation.rawValue, focusedOrProjectId: nil
        ))
        #expect(!PhoneWorkspaceEventPolicy.shouldDeferPreBoardAsk(
            homeSupportsWorkspace: true, boardLoaded: false, savedProjectFocus: "project/1",
            channel: PhoneRequest.converse.rawValue, focusedOrProjectId: "project/1"
        ))
        #expect(!PhoneWorkspaceEventPolicy.shouldDeferPreBoardAsk(
            homeSupportsWorkspace: true, boardLoaded: true, savedProjectFocus: "project/1",
            channel: PhoneRequest.converse.rawValue, focusedOrProjectId: nil
        ))
        #expect(!PhoneWorkspaceEventPolicy.shouldDeferPreBoardAsk(
            homeSupportsWorkspace: true, boardLoaded: false, savedProjectFocus: nil,
            channel: PhoneRequest.converse.rawValue, focusedOrProjectId: nil
        ))
        #expect(!PhoneWorkspaceEventPolicy.shouldDeferPreBoardAsk(
            homeSupportsWorkspace: false, boardLoaded: false, savedProjectFocus: "project/1",
            channel: PhoneRequest.converse.rawValue, focusedOrProjectId: nil
        ))
    }
}
