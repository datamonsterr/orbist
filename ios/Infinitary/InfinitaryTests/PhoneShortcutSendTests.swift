import XCTest
@testable import Infinitary
@testable import InfinitaryKit

/// INF-7418, piece 2 of INF-7404's approved plan: Message your first mate "sends over the phone's own pinned connection
/// through the existing send path, confirms only after the computer accepts, gives up at 15 seconds saying nothing was
/// sent, and never queues or retries". Each case sends through the action's own send, joined to the disposable real-core
/// home, and reads what that home's first mate kept.
@MainActor final class PhoneShortcutSendTests: XCTestCase {
    /// Whether this test took the home's connection away, so its end brings it back for the next test.
    private var away = false

    private func home(_ command: String, method: String = "POST", body: String? = nil) async throws -> [String: Any] {
        let control = try XCTUnwrap(ProcessInfo.processInfo.environment["PHONE_TEST_HOME"])
        var request = URLRequest(url: try XCTUnwrap(URL(string: control + "/" + command)))
        request.httpMethod = method
        request.httpBody = body.map { Data($0.utf8) }
        let (data, response) = try await URLSession.shared.data(for: request)
        XCTAssertEqual((response as? HTTPURLResponse)?.statusCode, 200, String(decoding: data, as: UTF8.self))
        return try XCTUnwrap(JSONSerialization.jsonObject(with: data) as? [String: Any])
    }

    private func until(_ what: String, _ done: () -> Bool) async throws {
        var deadline = PhoneWaitDeadline(30)
        while !done() {
            if deadline.expired() { throw PhoneError.refused("Never saw: \(what)") }
            try await Task.sleep(for: .seconds(PhoneWaitDeadline.tick))
        }
    }

    /// How many messages the home's first mate kept with exactly these words. The home outlives one run of the tests,
    /// so each case counts the copies its own send added.
    private func kept(_ words: String) async throws -> Int {
        let state = try await home("talk-state", method: "GET")
        let asks = try XCTUnwrap(state["asks"] as? [[String: Any]])
        return asks.filter { $0["text"] as? String == words }.count
    }

    /// The home's talk state reads the record of the task its talk fixture keeps, which the home seeds once.
    private func talkFixture() async throws {
        let control = try XCTUnwrap(ProcessInfo.processInfo.environment["PHONE_TEST_HOME"])
        let (_, response) = try await URLSession.shared.data(from: try XCTUnwrap(URL(string: control + "/talk-state")))
        if (response as? HTTPURLResponse)?.statusCode != 200 { _ = try await home("talk-fixture") }
    }

    private func joined() async throws -> ReadOnlySession {
        _ = try await home("remove")
        try await talkFixture()
        let invitation = try await home("link")
        let link = try JoinLink(XCTUnwrap(invitation["link"] as? String))
        let phone = try PhoneIdentity.loadOrCreate()
        let transport = PinnedTransport(pin: link.pin, phone: phone, purpose: .pairing)
        let mac = try await transport.pair(link, name: "Shortcut send test phone")
        transport.close()
        let session = ReadOnlySession(mac: mac, phone: phone)
        session.start()
        try await until("the computer in reach with changes on") { session.canChange }
        return session
    }

    func testASendTheComputerAcceptsSaysSentAndArrivesOnce() async throws {
        #if !targetEnvironment(simulator)
        throw PhoneError.refused("This check requires a disposable simulator.")
        #endif
        let session = try await joined()
        defer { session.stop() }
        let words = "Ask the harbour master when the night ferry sails."
        let before = try await kept(words)
        let sent = await PhoneShortcut.send(words, on: session)
        XCTAssertEqual(sent, .sent)
        let copies = try await kept(words)
        XCTAssertEqual(copies - before, 1, "The computer keeps the message once, before the action says Sent")
    }

    func testASendWhoseAnswerIsLostSaysToCheckAndIsNotSentAgain() async throws {
        #if !targetEnvironment(simulator)
        throw PhoneError.refused("This check requires a disposable simulator.")
        #endif
        let session = try await joined()
        defer { session.stop() }
        // The home takes the message, then the connection drops before its answer reaches the phone.
        _ = try await home("lose-reply")
        addTeardownBlock { @MainActor in if self.away { _ = try? await self.home("online") } }
        away = true
        let words = "Count the buoys past the breakwater."
        let before = try await kept(words)
        let sent = await PhoneShortcut.send(words, on: session)
        XCTAssertEqual(sent, .unconfirmed)
        // Losing the answer closes the home's own connection too; it comes back as a computer does.
        _ = try await home("online")
        away = false
        try await until("the computer in reach again") { session.canChange }
        let copies = try await kept(words)
        XCTAssertEqual(copies - before, 1, "The message arrived once and the phone never sent it again")
    }

    func testASendWhoseAnswerStallsGivesUpAtTheLimitAndIsNotSentAgain() async throws {
        #if !targetEnvironment(simulator)
        throw PhoneError.refused("This check requires a disposable simulator.")
        #endif
        let session = try await joined()
        defer { session.stop() }
        // The home takes the message and holds its answer past the limit on a connection that stays open, so only the
        // action's own limit ends the wait, well inside the about 30 seconds Shortcuts gives an action.
        let held = PhoneShortcut.sendLimit + .seconds(5)
        _ = try await home("lose-reply", body: #"{"holdMs":\#(held.components.seconds * 1000)}"#)
        let words = "Ring the fog bell at the harbour mouth."
        let before = try await kept(words)
        let started = ContinuousClock.now
        let sent = await PhoneShortcut.send(words, on: session)
        let waited = ContinuousClock.now - started
        XCTAssertEqual(sent, .unconfirmed)
        XCTAssertGreaterThanOrEqual(waited, PhoneShortcut.sendLimit, "It waits for the answer for the whole limit")
        XCTAssertLessThan(waited, PhoneShortcut.sendLimit + .seconds(2), "It gives up on the answer at the limit")
        // The held answer arrives after the action gave up; nothing sends the words again.
        try await Task.sleep(for: held - waited + .seconds(1))
        let copies = try await kept(words)
        XCTAssertEqual(copies - before, 1, "The message arrived once and the phone never sent it again")
    }

    func testASendWhileTheComputerIsOutOfReachSaysNothingWasSent() async throws {
        #if !targetEnvironment(simulator)
        throw PhoneError.refused("This check requires a disposable simulator.")
        #endif
        let session = try await joined()
        defer { session.stop() }
        _ = try await home("offline")
        addTeardownBlock { @MainActor in if self.away { _ = try? await self.home("online") } }
        away = true
        try await until("the computer out of reach") { !session.canMessage }
        let words = "Light the lamp on the north pier."
        let before = try await kept(words)
        let started = ContinuousClock.now
        let sent = await PhoneShortcut.send(words, on: session)
        let waited = ContinuousClock.now - started
        XCTAssertEqual(sent, .outOfReach)
        XCTAssertGreaterThanOrEqual(waited, PhoneShortcut.sendLimit, "It tries the computer for the whole limit")
        XCTAssertLessThan(waited, PhoneShortcut.sendLimit + .seconds(2), "It gives up at the limit")
        _ = try await home("online")
        away = false
        try await until("the computer in reach again") { session.canChange }
        let copies = try await kept(words)
        XCTAssertEqual(copies - before, 0, "Nothing was queued to go once the computer came back")
    }
}
