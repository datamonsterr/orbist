import Foundation
import Testing
@testable import InfinitaryKit

@Suite(.timeLimit(.minutes(1))) struct PhoneSampleTests {
    private typealias Frame = [String: Any]

    private func receive(_ socket: PhoneSampleSocket) async throws -> Frame {
        guard case .string(let text) = try await socket.receive() else { throw URLError(.badServerResponse) }
        return try #require(JSONSerialization.jsonObject(with: Data(text.utf8)) as? Frame)
    }

    private func invoke(_ socket: PhoneSampleSocket, _ channel: String, _ args: [Any]) async throws -> Frame {
        let data = try JSONSerialization.data(withJSONObject: ["t": "invoke", "id": 1, "channel": channel, "args": args])
        try await socket.send(.string(String(decoding: data, as: UTF8.self)))
        return try await receive(socket)
    }

    @Test func noteOnlyReplySurvivesThreadReloadAndPagesWithMessages() async throws {
        let home = PhoneSampleHome()
        defer { withExtendedLifetime(home) {} }
        let socket = home.connect()
        _ = try await invoke(socket, PhoneRequest.converse.rawValue, [["text": " Hello "]])
        _ = try await receive(socket)
        let note = ["key": "p1", "kind": "paragraph", "excerpt": "Garden", "comment": "Keep this"]
        let reply: Frame = ["text": "", "notes": [note]]
        let sent = try await invoke(socket, PhoneCardRequest.reply.rawValue, ["sample-photo", reply])
        #expect(sent["ok"] as? Bool == true)
        let push = try await receive(socket)
        let read = try await invoke(socket, PhoneCardRequest.thread.rawValue, ["sample-photo"])
        for thread in [push["payload"], read["value"]] {
            let messages = try #require((thread as? Frame)?["messages"] as? [Frame])
            #expect(messages.count == 2)
            #expect(messages.first?["notes"] as? [[String: String]] == [note])
            #expect(messages.last?["text"] as? String == PhoneMessages.phoneSampleReply())
        }
        let newest = try await invoke(socket, PhoneRequest.conversation.rawValue, [["limit": 1]])
        let page = try decodePage(newest)
        #expect(page.more)
        let cursor = try #require(page.rounds.first)
        #expect(cursor.you == "Keep this")
        #expect(cursor.card?.id == "sample-photo")
        let before: Frame = ["id": cursor.id, "at": cursor.at]
        let earlier = try await invoke(socket, PhoneRequest.conversation.rawValue, [["limit": 1, "before": before]])
        let previous = try decodePage(earlier)
        #expect(!previous.more)
        #expect(previous.rounds.first?.you == "Hello")
    }

    private func decodePage(_ frame: Frame) throws -> PhoneConversationPage {
        let value = try #require(frame["value"] as? Frame)
        return try JSONDecoder().decode(PhoneConversationPage.self, from: JSONSerialization.data(withJSONObject: value))
    }

    @Test func collapsedThreadShowsCommentOrExcerptUnlessThereAreWords() {
        func cue(_ words: String, _ comment: String) -> String {
            let note = PhoneJSON.object(["comment": .string(comment), "excerpt": .string("Garden")])
            return PhoneSentLine.cue(.object(["who": .string("captain"), "text": .string(words), "notes": .array([note])]))
        }
        #expect(cue("", "Keep this") == "Keep this")
        #expect(cue("", " ") == "Garden")
        #expect(cue("Yes", "Keep this") == "Yes")
    }

    @Test func invalidRepliesLeaveConversationEmpty() async throws {
        let home = PhoneSampleHome()
        defer { withExtendedLifetime(home) {} }
        let socket = home.connect()
        for args: [Any] in [["missing", ["text": "Hello"]], ["sample-photo"],
                            ["sample-photo", ["text": String(repeating: "x", count: PhoneLimits.reply + 1)]]] {
            let result = try await invoke(socket, PhoneCardRequest.reply.rawValue, args)
            #expect(result["ok"] as? Bool == false)
        }
        let read = try await invoke(socket, PhoneRequest.conversation.rawValue, [["limit": 1]])
        #expect(((read["value"] as? Frame)?["rounds"] as? [Frame])?.isEmpty == true)
    }

    @Test func boardIncludesObservatoryAndWelcomeAdvertisesWorkspaceCapabilities() async throws {
        let home = PhoneSampleHome()
        defer { withExtendedLifetime(home) {} }
        let socket = home.connect()
        let helloData = try JSONSerialization.data(withJSONObject: ["t": "hello", "protocolVersion": PhoneContract.version])
        try await socket.send(.string(String(decoding: helloData, as: UTF8.self)))
        let welcome = try await receive(socket)
        let capabilities = PhoneWorkspaceWelcome.read(from: welcome)
        #expect(capabilities.hasOrbistWorkspace)
        #expect(capabilities.hasOrbistKeyedAsks)
        #expect(capabilities.orbistPairingId != nil)

        let boardResult = try await invoke(socket, PhoneRequest.board.rawValue, [])
        let boardValue = try #require(boardResult["value"] as? Frame)
        let board = try JSONDecoder().decode(PhoneBoard.self, from: JSONSerialization.data(withJSONObject: boardValue))
        let pills = PhoneProjectFocus.pills(board, includeEmpty: true)
        #expect(pills.projects.map(\.id) == ["p-sample", "p-observatory"])
        #expect(pills.projects.last?.name == "Observatory")
    }

    @Test func scopedConverseThreadPagingAndLastTurnStayIsolated() async throws {
        let home = PhoneSampleHome()
        defer { withExtendedLifetime(home) {} }
        let socket = home.connect()

        // Send in Observatory and in Garden club, plus Global (absent focusedProjectId).
        _ = try await invoke(socket, PhoneRequest.converse.rawValue, [["text": "Obs 1", "focusedProjectId": "p-observatory", "key": "k-obs-1"]])
        _ = try await receive(socket)
        // Re-sending the same key must not duplicate the round.
        let dup = try await invoke(socket, PhoneRequest.converse.rawValue, [["text": "Obs 1", "focusedProjectId": "p-observatory", "key": "k-obs-1"]])
        #expect(dup["ok"] as? Bool == true)
        _ = try await invoke(socket, PhoneRequest.converse.rawValue, [["text": "Obs 2", "focusedProjectId": "p-observatory", "key": "k-obs-2"]])
        _ = try await receive(socket)
        _ = try await invoke(socket, PhoneRequest.converse.rawValue, [["text": "Garden 1", "focusedProjectId": "p-sample", "key": "k-gdn-1"]])
        _ = try await receive(socket)
        _ = try await invoke(socket, PhoneRequest.converse.rawValue, [["text": "Global 1", "key": "k-glb-1"]])
        _ = try await receive(socket)

        // Scoped conversation paging for Observatory returns only Observatory rounds.
        let obsPage1 = try decodePage(try await invoke(socket, PhoneRequest.conversation.rawValue, [["projectId": "p-observatory", "limit": 1]]))
        #expect(obsPage1.more)
        #expect(obsPage1.rounds.map(\.you) == ["Obs 2"])
        let cursor = try #require(obsPage1.rounds.first)
        let obsPage2 = try decodePage(try await invoke(socket, PhoneRequest.conversation.rawValue, [["projectId": "p-observatory", "limit": 1, "before": ["id": cursor.id, "at": cursor.at]]]))
        #expect(!obsPage2.more)
        #expect(obsPage2.rounds.map(\.you) == ["Obs 1"])

        // Global scope sees only Global rounds.
        let globalPage = try decodePage(try await invoke(socket, PhoneRequest.conversation.rawValue, [["projectId": "global", "limit": 10]]))
        #expect(globalPage.rounds.map(\.you) == ["Global 1"])

        // Aggregate (no projectId) sees all 4 rounds.
        let allPage = try decodePage(try await invoke(socket, PhoneRequest.conversation.rawValue, [["limit": 10]]))
        #expect(allPage.rounds.map(\.you) == ["Global 1", "Garden 1", "Obs 2", "Obs 1"])

        // Scoped last-turn returns each scope's newest turn.
        let obsTurn = try await invoke(socket, PhoneRequest.lastTurn.rawValue, [["projectId": "p-observatory"]])
        #expect((obsTurn["value"] as? Frame)?["you"] as? String == "Obs 2")
        let gdnTurn = try await invoke(socket, PhoneRequest.lastTurn.rawValue, [["projectId": "p-sample"]])
        #expect((gdnTurn["value"] as? Frame)?["you"] as? String == "Garden 1")
    }
}
