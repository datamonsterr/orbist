#if os(macOS)
import Foundation
import InfinitaryKit
import PhoneTestIdentity
import XCTest

/// The kit against a private orbist-headless coordinator (scripts/test-ios-coordinator): it pairs by a one-use loopback
/// invitation, reads the empty Moonrise and Harbor projects, sends keyed text into Moonrise, and checks scope, paging,
/// search, the task record and its crewmate brief. Never print the invitation, its key or code, or the pairing id.
@MainActor final class OrbistWorkspaceHostTests: XCTestCase {
    func testPairScopedMessages() async throws {
        guard let path = ProcessInfo.processInfo.environment["ORBIST_WORKSPACE_INVITE_FILE"], !path.isEmpty else {
            throw XCTSkip("Run scripts/test-ios-coordinator, which sets ORBIST_WORKSPACE_INVITE_FILE")
        }
        let mode = try FileManager.default.attributesOfItem(atPath: path)[.posixPermissions] as? NSNumber
        XCTAssertEqual(mode?.intValue, 0o600, "The invitation file is private to its owner")
        let link = try JoinLink(String(contentsOfFile: path, encoding: .utf8))
        guard link.routes.count == 1, link.routes[0].hasPrefix("127.0.0.1:") else {
            return XCTFail("Expected one direct loopback route")
        }

        let phone = try ScratchPhone.identity()
        let transport = PinnedTransport(pin: link.pin, phone: phone, purpose: .pairing)
        defer { transport.close() }
        let mac = try await transport.pair(link, name: "Swift workspace phone")
        let session = ReadOnlySession(mac: mac, phone: phone)
        defer { session.stop() }
        session.start()
        try await poll("write access and a first board") { session.canChange && session.board != nil }
        XCTAssertTrue(session.homeSupportsWorkspace, "The welcome lists orbist-workspace-v1")
        XCTAssertTrue(session.homeSupportsKeyedAsks, "The welcome lists orbist-keyed-asks-v1")
        XCTAssertFalse((session.orbistPairingId ?? "").isEmpty, "The welcome names this grant")

        let automation = try await session.request(.automations, as: PhoneJSON.self)
        XCTAssertEqual(automation["rules"], .array([]))
        let integrations = try await session.request(.integrations, as: PhoneJSON.self)
        XCTAssertEqual(integrations["integrations"], .array([]))
        for _ in 1...2 {
            let reply = try await session.request(.automationPauseAll, args: [["key": "swift-pause-1"]], as: PhoneJSON.self)
            XCTAssertTrue(reply["ok"].flag)
        }
        let paused = try await session.request(.automations, as: PhoneJSON.self)
        XCTAssertTrue(paused["paused"].flag)

        let empty = try await session.request(.board, as: PhoneBoard.self)
        let moonrise = try XCTUnwrap(empty.projects.first { $0.name == "Moonrise" }?.id, "Moonrise is listed")
        let harbor = try XCTUnwrap(empty.projects.first { $0.name == "Harbor" }?.id, "Harbor is listed")
        XCTAssertNotEqual(moonrise, harbor)
        for project in [moonrise, harbor] {
            XCTAssertTrue(empty.tasks.allSatisfy { $0.projectId != project }, "A new project holds no tasks")
            let page = try await session.readConversation(limit: 5, projectId: project)
            XCTAssertTrue(page.rounds.isEmpty, "A new project holds no rounds")
        }

        let first = "Check the dew heater on the refractor"
        let second = "Log tonight's Perseid count"
        let ask: [String: Any] = ["text": first, "focusedProjectId": moonrise, "key": "swift-moonrise-1"]
        for attempt in 1...2 {
            let sent = try await session.request(.converse, args: [ask], as: PhoneJSON.self)
            XCTAssertTrue(sent["ok"].flag, "Keyed ask attempt \(attempt) is accepted")
        }
        try await poll("the keyed ask in Moonrise") {
            try await self.said(first, in: moonrise, session) == 1
        }
        let repeated = try await session.readConversation(limit: 20, projectId: moonrise)
        XCTAssertEqual(repeated.rounds.filter { $0.you == first }.count, 1, "A repeated key makes one round")
        XCTAssertTrue(repeated.rounds.allSatisfy { $0.at > 0 }, "The computer timed every round it holds")
        let elsewhere = try await session.readConversation(limit: 20, projectId: harbor)
        XCTAssertTrue(elsewhere.rounds.isEmpty, "Harbor holds none of Moonrise's rounds")

        let next: [String: Any] = ["text": second, "focusedProjectId": moonrise, "key": "swift-moonrise-2"]
        let sent = try await session.request(.converse, args: [next], as: PhoneJSON.self)
        XCTAssertTrue(sent["ok"].flag, "A second distinct ask is accepted")
        try await poll("the second ask in Moonrise") { try await self.said(second, in: moonrise, session) == 1 }

        let newest = try await session.readConversation(limit: 1, projectId: moonrise)
        XCTAssertEqual(newest.rounds.count, 1, "A page holds at most its limit")
        XCTAssertTrue(newest.more, "Moonrise has an earlier round")
        let earlier = try await session.readConversation(before: newest.rounds.first, limit: 5, projectId: moonrise)
        XCTAssertFalse(earlier.more, "Two rounds fit two pages of one")
        let paged = newest.rounds + earlier.rounds
        XCTAssertEqual(Set(paged.map(\.id)).count, paged.count, "Paging repeats no round")
        XCTAssertEqual(Set(paged.map(\.you)), [first, second], "Paging reads both asks once")
        let harborAfter = try await session.readConversation(limit: 20, projectId: harbor)
        XCTAssertTrue(harborAfter.rounds.isEmpty, "Harbor still holds no rounds")

        let found = try await session.request(.search, args: ["perseid"], as: [PhoneTask].self)
        XCTAssertEqual(found.map(\.title), [second], "Search finds the one matching task")
        let task = try XCTUnwrap(found.first)
        XCTAssertEqual(task.projectId, moonrise, "The found task sits in Moonrise")
        let nothing = try await session.request(.search, args: ["no such words anywhere"], as: [PhoneTask].self)
        XCTAssertTrue(nothing.isEmpty, "No match is an empty list")

        let board = try await session.request(.board, as: PhoneBoard.self)
        XCTAssertEqual(board.tasks.filter { $0.projectId == moonrise }.map(\.title).sorted(), [first, second].sorted())
        XCTAssertTrue(board.tasks.allSatisfy { $0.projectId != harbor }, "Harbor still holds no tasks")

        let record = try await session.readDetail(task.id)
        XCTAssertEqual(record.id, task.id)
        XCTAssertEqual(record.title, second)
        XCTAssertEqual(record.projectId, moonrise)
        let crew = try await session.readCrew(task.id)
        XCTAssertEqual(crew?.taskId, task.id)
        XCTAssertTrue(crew?.lines.contains { $0.text?.contains(second) == true } == true,
                      "The crewmate's brief carries the ask")
    }

    private func said(_ words: String, in project: String, _ session: ReadOnlySession) async throws -> Int {
        try await session.readConversation(limit: 20, projectId: project).rounds.filter { $0.you == words }.count
    }

    private func poll(_ step: String, until ready: () async throws -> Bool) async throws {
        let deadline = ContinuousClock.now + .seconds(20)
        while try await ready() == false {
            guard ContinuousClock.now < deadline else {
                throw PhoneError.refused("Timed out waiting for \(step)")
            }
            try await Task.sleep(for: .milliseconds(100))
        }
    }
}
#endif
