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
}
