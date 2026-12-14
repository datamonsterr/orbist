#if os(macOS)
import Darwin
import Foundation
@testable import InfinitaryKit
import PhoneTestIdentity
import XCTest

@MainActor final class OrbistPhoneHostTests: XCTestCase {
    func testPairMessageAndAnswer() async throws {
        guard let path = ProcessInfo.processInfo.environment["ORBIST_PHONE_HOST"], !path.isEmpty else {
            throw XCTSkip("Run scripts/test-ios-phone or set ORBIST_PHONE_HOST to the orbist-mobile executable")
        }
        let files = FileManager.default
        let root = files.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try files.createDirectory(at: root, withIntermediateDirectories: false, attributes: [.posixPermissions: 0o700])
        defer { try? files.removeItem(at: root) }

        let invite = root.appendingPathComponent("join")
        let host = Process()
        let input = Pipe()
        host.executableURL = URL(fileURLWithPath: path)
        host.arguments = ["--bind", "127.0.0.1:0", "--state", root.appendingPathComponent("state").path,
                          "--link-file", invite.path]
        host.standardInput = input
        host.standardOutput = FileHandle.nullDevice
        host.standardError = FileHandle.standardError
        host.environment = ProcessInfo.processInfo.environment.merging(["ORBIST_PHONE_TEST_DIAGNOSTICS": "1"]) { _, value in value }
        try host.run()
        defer {
            try? input.fileHandleForWriting.close()
            if host.isRunning { kill(host.processIdentifier, SIGKILL) }
        }

        // The host writes its private file before serving. Never print the URL, even on failure.
        var invitation: JoinLink?
        try await waitFor("private invitation") {
            invitation = try? JoinLink(String(contentsOf: invite, encoding: .utf8))
            return invitation != nil
        }
        let link = try XCTUnwrap(invitation)
        guard link.routes.count == 1, link.routes[0].hasPrefix("127.0.0.1:") else {
            return XCTFail("Expected one direct loopback route")
        }
        let phone = try ScratchPhone.identity()
        let transport = PinnedTransport(pin: link.pin, phone: phone, purpose: .pairing)
        defer { transport.close() }
        let mac = try await transport.pair(link, name: "Swift test phone") {
            print("Orbist first pairing \($0)")
        }

        let replay = PinnedTransport(pin: link.pin, phone: try ScratchPhone.another(), purpose: .pairing)
        defer { replay.close() }
        do {
            _ = try await replay.pair(link, name: "Second phone") {
                print("Orbist replay \($0)")
            }
            XCTFail("A second phone reused the invitation")
        } catch PhoneError.refused(let reason) {
            XCTAssertEqual(reason, PhoneMessages.phonePairLinkSpent())
        }

        let session = ReadOnlySession(mac: mac, phone: phone)
        defer { session.stop() }
        print("Orbist WebSocket hello")
        session.start()
        try await waitFor("paired session with write access") { session.canChange }

        print("Orbist welcome with write access, sending message")
        let message = "Ready for review"
        let sent = try await session.request(.converse, args: [message], as: PhoneJSON.self)
        XCTAssertTrue(sent["ok"].flag)
        let page = try await session.readConversation(limit: 1, projectId: nil)
        XCTAssertEqual(page.rounds.first?.you, message)

        XCTAssertTrue(session.cards.isEmpty)
        try input.fileHandleForWriting.write(contentsOf: Data("question Proceed?\n".utf8))
        try await waitFor("new question") { !session.cards.isEmpty }
        let card = try XCTUnwrap(session.cards.first)
        XCTAssertEqual(card.body, "<p>Proceed?</p>")
        let yes = try XCTUnwrap(card.actions.first { $0["label"].text == "Yes" })
        print("Orbist sending answer")
        _ = try await session.ask(.act, [.string(card.id), yes["id"], .string("chrome"),
                                         .object([:]), card.submission()])
        try await waitFor("answered card to leave the board") { session.cards.isEmpty }

        try input.fileHandleForWriting.write(contentsOf: Data("quit\n".utf8))
        try await waitFor("host exit") { !host.isRunning }
        XCTAssertEqual(host.terminationStatus, 0)
    }

    private func waitFor(_ step: String, until ready: () -> Bool) async throws {
        let deadline = ContinuousClock.now + .seconds(10)
        while !ready() {
            guard ContinuousClock.now < deadline else {
                throw PhoneError.refused("Timed out waiting for \(step)")
            }
            try await Task.sleep(for: .milliseconds(50))
        }
    }
}
#endif
