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
}
