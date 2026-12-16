#if os(macOS) && DEBUG
import Foundation
import Testing
@testable import InfinitaryKit

@Suite(.timeLimit(.minutes(1)))
@MainActor
struct PhoneSessionScopeTests {
    private final class FakeServerSocket: PhoneSocket, @unchecked Sendable {
        private let lock = NSLock()
        private var inbound: [String] = []
        private var reader: CheckedContinuation<URLSessionWebSocketTask.Message, Error>?
        private var ended = false
        private var sentFrames: [[String: Any]] = []
        @MainActor var onInvoke: (@MainActor (_ id: Int, _ channel: String, _ args: [Any], _ socket: FakeServerSocket) -> Void)?

        func send(_ message: URLSessionWebSocketTask.Message) async throws {
            guard !lock.withLock({ ended }) else { throw URLError(.networkConnectionLost) }
            guard case .string(let text) = message,
                  let frame = try? JSONSerialization.jsonObject(with: Data(text.utf8)) as? [String: Any] else { return }
            lock.withLock { sentFrames.append(frame) }
            if frame["t"] as? String == "hello" {
                deliver([
                    "t": "welcome",
                    "epoch": "fake-epoch",
                    "seq": 1,
                    "catchUp": "reload",
                    "access": "full",
                    "protocolVersion": PhoneContract.version,
                    "name": "Fake Mac",
                    "changes": [PhoneWorkspaceContract.orbistWorkspace, PhoneWorkspaceContract.orbistKeyedAsks],
                    "orbistPairingId": "pair-fake-1",
                ])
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

        func sendPing(pongReceiveHandler: @escaping @Sendable (Error?) -> Void) {
            let isEnded = lock.withLock { ended }
            pongReceiveHandler(isEnded ? URLError(.networkConnectionLost) : nil)
        }

        func cancel(with closeCode: URLSessionWebSocketTask.CloseCode, reason: Data?) {
            lock.lock()
            ended = true
            let waiting = reader; reader = nil; inbound = []
            lock.unlock()
            waiting?.resume(throwing: URLError(.networkConnectionLost))
        }

        var closeCode: URLSessionWebSocketTask.CloseCode { .invalid }
    }

    @Test func sampleSessionIgnoresUserDefaultsProjectFocus() async throws {
        UserDefaults.standard.set("p-observatory", forKey: "projectFocus.sample")
        defer { UserDefaults.standard.removeObject(forKey: "projectFocus.sample") }

        let session = ReadOnlySession.sample()
        defer { session.stop() }
        #expect(session.savedProjectFocus == nil)
        #expect(session.projectFocus == nil)

        session.start()
        try await waitUntil { session.contact == "in-reach" && session.board != nil }
        #expect(session.projectFocus == nil)

        session.savedProjectFocus = "p-observatory"
        #expect(session.projectFocus == "p-observatory")
        // Writing on sample must not overwrite or persist UserDefaults.
        #expect(UserDefaults.standard.string(forKey: "projectFocus.sample") == "p-observatory")
    }

    @Test func staleFocusReconcilesWithBoardWithoutPreBoardAggregateLeakOrSocketDrop() async throws {
        let pin = "pin-stale-\(UUID().uuidString)"
        PhoneProjectFocus.save("p-deleted", computer: pin)
        defer { PhoneProjectFocus.save(nil, computer: pin) }

        let mac = JoinedMac(addresses: ["127.0.0.1:9999"], pin: pin, deviceID: "dev-1", name: "Fake Mac")
        let session = ReadOnlySession(mac: mac, phone: nil, testSocketProvider: nil)
        var invokeChannels: [(String, [[String: Any]])] = []
        let socket = FakeServerSocket()
        socket.onInvoke = { id, channel, args, sock in
            let dictArgs = args.compactMap { $0 as? [String: Any] }
            invokeChannels.append((channel, dictArgs))
            switch channel {
            case PhoneContract.cards, PhoneContract.feed, PhoneRequest.computers.rawValue:
                sock.deliver(["t": "result", "id": id, "ok": true, "value": []])
            case PhoneRequest.firstRun.rawValue:
                sock.deliver(["t": "result", "id": id, "ok": true, "value": ["gateOpen": false, "welcomedAt": NSNull(), "firstTurnAt": 1]])
            case PhoneRequest.board.rawValue:
                sock.deliver(["t": "result", "id": id, "ok": true, "value": [
                    "seq": 1,
                    "tasks": [],
                    "projects": [
                        ["id": "global", "key": "GLB", "name": "Global", "archived": false],
                        ["id": "p-alive", "key": "ALV", "name": "Alive", "archived": false],
                    ],
                ]])
            case PhoneRequest.lastTurn.rawValue:
                if let pid = dictArgs.first?["projectId"] as? String, pid == "p-deleted" {
                    sock.deliver(["t": "result", "id": id, "ok": false, "error": ["message": "unknown project"]])
                } else {
                    sock.deliver(["t": "result", "id": id, "ok": true, "value": ["you": "Aggregate hi", "sentAt": 1000]])
                }
            case PhoneRequest.conversationState.rawValue:
                if let pid = dictArgs.first?["projectId"] as? String, pid == "p-deleted" {
                    sock.deliver(["t": "result", "id": id, "ok": false, "error": ["message": "unknown project"]])
                } else {
                    sock.deliver(["t": "result", "id": id, "ok": true, "value": ["busy": false]])
                }
            case PhoneRequest.conversation.rawValue:
                sock.deliver(["t": "result", "id": id, "ok": true, "value": ["rounds": [], "more": false]])
            default:
                sock.deliver(["t": "result", "id": id, "ok": true, "value": [:]])
            }
        }
        session.testSocketProvider = { socket }
        defer { session.stop() }
        session.start()

        try await waitUntil { session.contact == "in-reach" && session.board != nil && session.lastTurn != nil }
        #expect(session.projectFocus == nil)
        #expect(session.savedProjectFocus == nil)
        #expect(session.lastTurn?.you == "Aggregate hi")
        // Verify lastTurn was not invoked before board while savedProjectFocus was non-nil.
        let boardIndex = try #require(invokeChannels.firstIndex { $0.0 == PhoneRequest.board.rawValue })
        let firstTurnIndex = try #require(invokeChannels.firstIndex { $0.0 == PhoneRequest.lastTurn.rawValue })
        #expect(firstTurnIndex > boardIndex)
    }

    @Test func preBoardConverseAskDoesNotSilentlyWidenWhenFocusSaved() async throws {
        let pin = "pin-preboard-\(UUID().uuidString)"
        PhoneProjectFocus.save("p-1", computer: pin)
        defer { PhoneProjectFocus.save(nil, computer: pin) }

        let mac = JoinedMac(addresses: ["127.0.0.1:9999"], pin: pin, deviceID: "dev-pre", name: "Fake Mac")
        let session = ReadOnlySession(mac: mac, phone: nil, testSocketProvider: nil)
        var pendingBoardId: Int?
        var converseAttempts = 0
        let socket = FakeServerSocket()
        socket.onInvoke = { id, channel, _, sock in
            switch channel {
            case PhoneContract.cards, PhoneContract.feed, PhoneRequest.computers.rawValue:
                sock.deliver(["t": "result", "id": id, "ok": true, "value": []])
            case PhoneRequest.firstRun.rawValue:
                sock.deliver(["t": "result", "id": id, "ok": true, "value": ["gateOpen": false, "welcomedAt": NSNull(), "firstTurnAt": 1]])
            case PhoneRequest.board.rawValue:
                pendingBoardId = id
            case PhoneRequest.converse.rawValue:
                converseAttempts += 1
                sock.deliver(["t": "result", "id": id, "ok": true, "value": ["ok": true]])
            default:
                sock.deliver(["t": "result", "id": id, "ok": true, "value": [:]])
            }
        }
        session.testSocketProvider = { socket }
        defer { session.stop() }
        session.start()

        try await waitUntil { session.contact == "in-reach" && pendingBoardId != nil }
        #expect(session.board == nil)
        #expect(session.projectFocus == nil)

        do {
            _ = try await session.request(
                .converse,
                args: [PhoneScopedQuery.conversePayload(text: "Pre-board", focusedProjectId: session.projectFocus)],
                as: PhoneJSON.self
            )
            Issue.record("Expected pre-board converse ask to fail instead of widening to Global")
        } catch let error as PhoneError {
            guard case .unavailable = error else {
                Issue.record("Expected PhoneError.unavailable, got \(error)")
                return
            }
        }
        #expect(converseAttempts == 0)
    }

    @Test func refusedScopedReadDoesNotDropSocketAndNilFocusRefreshesOnScopedEvents() async throws {
        let mac = JoinedMac(addresses: ["127.0.0.1:9999"], pin: "pin-events-\(UUID().uuidString)", deviceID: "dev-2", name: "Fake Mac")
        let session = ReadOnlySession(mac: mac, phone: nil, testSocketProvider: nil)
        var turnCount = 0
        var refusedTurnCount = 0
        var stateCount = 0
        let socket = FakeServerSocket()
        socket.onInvoke = { id, channel, args, sock in
            switch channel {
            case PhoneContract.cards, PhoneContract.feed, PhoneRequest.computers.rawValue:
                sock.deliver(["t": "result", "id": id, "ok": true, "value": []])
            case PhoneRequest.firstRun.rawValue:
                sock.deliver(["t": "result", "id": id, "ok": true, "value": ["gateOpen": false, "welcomedAt": NSNull(), "firstTurnAt": 1]])
            case PhoneRequest.board.rawValue:
                sock.deliver(["t": "result", "id": id, "ok": true, "value": [
                    "seq": 1,
                    "tasks": [],
                    "projects": [
                        ["id": "global", "key": "GLB", "name": "Global", "archived": false],
                        ["id": "p-1", "key": "ONE", "name": "One", "archived": false],
                    ],
                ]])
            case PhoneRequest.lastTurn.rawValue:
                turnCount += 1
                if (args.first as? [String: Any])?["projectId"] as? String == "p-1" {
                    refusedTurnCount += 1
                    sock.deliver(["t": "result", "id": id, "ok": false, "error": ["message": "scope gone"]])
                } else {
                    sock.deliver(["t": "result", "id": id, "ok": true, "value": ["you": "Turn \(turnCount)", "sentAt": Double(turnCount * 1000)]])
                }
            case PhoneRequest.conversationState.rawValue:
                stateCount += 1
                sock.deliver(["t": "result", "id": id, "ok": true, "value": ["busy": stateCount == 2]])
            case PhoneRequest.conversation.rawValue:
                sock.deliver(["t": "result", "id": id, "ok": true, "value": ["rounds": [], "more": false]])
            default:
                sock.deliver(["t": "result", "id": id, "ok": true, "value": [:]])
            }
        }
        session.testSocketProvider = { socket }
        defer { session.stop() }
        session.start()

        try await waitUntil { session.contact == "in-reach" && session.board != nil && session.lastTurn != nil }
        // Scoped refusal must be requested and processed without dropping the socket.
        session.savedProjectFocus = "p-1"
        try await waitUntil { refusedTurnCount == 1 }
        // Round-trip a read after the refusal to prove the socket stayed open and processed the refusal.
        let stateAfterRefusal = try await session.request(.conversationState, args: [["projectId": "p-1"]], as: PhoneJSON.self)
        #expect(stateAfterRefusal["busy"].bool == true)
        #expect(session.lastTurn == nil)
        #expect(session.contact == "in-reach")

        // Return to All projects (nil focus): wait for focus-reset reads to settle before delivering pushes.
        let turnsBeforeReset = turnCount
        let statesBeforeReset = stateCount
        session.savedProjectFocus = nil
        try await waitUntil {
            turnCount > turnsBeforeReset && stateCount > statesBeforeReset && session.lastTurn != nil
        }

        let beforeTurn = turnCount
        let beforeState = stateCount
        socket.deliver(["t": "push", "seq": 2, "channel": "inf:event", "payload": ["type": "firstmate_reply", "projectId": "p-1"]])
        socket.deliver(["t": "push", "seq": 3, "channel": "inf:event", "payload": ["type": "firstmate_state", "projectId": "p-1", "busy": false]])
        try await waitUntil { turnCount > beforeTurn && stateCount > beforeState }
        #expect(session.contact == "in-reach")
    }

    @Test func staleFocusClearsOnFullBoardPushAndDeltaWithoutDuplicatedRefresh() async throws {
        let pin = "pin-push-\(UUID().uuidString)"
        PhoneProjectFocus.save("p-1", computer: pin)
        defer { PhoneProjectFocus.save(nil, computer: pin) }

        let mac = JoinedMac(addresses: ["127.0.0.1:9999"], pin: pin, deviceID: "dev-3", name: "Fake Mac")
        let session = ReadOnlySession(mac: mac, phone: nil, testSocketProvider: nil)
        var turnScopes: [String?] = []
        var stateScopes: [String?] = []
        let socket = FakeServerSocket()
        socket.onInvoke = { id, channel, args, sock in
            let pid = (args.first as? [String: Any])?["projectId"] as? String
            switch channel {
            case PhoneContract.cards, PhoneContract.feed, PhoneRequest.computers.rawValue:
                sock.deliver(["t": "result", "id": id, "ok": true, "value": []])
            case PhoneRequest.firstRun.rawValue:
                sock.deliver(["t": "result", "id": id, "ok": true, "value": ["gateOpen": false, "welcomedAt": NSNull(), "firstTurnAt": 1]])
            case PhoneRequest.board.rawValue:
                sock.deliver(["t": "result", "id": id, "ok": true, "value": [
                    "seq": 1,
                    "tasks": [],
                    "projects": [
                        ["id": "global", "key": "GLB", "name": "Global", "archived": false],
                        ["id": "p-1", "key": "ONE", "name": "One", "archived": false],
                        ["id": "p-2", "key": "TWO", "name": "Two", "archived": false],
                    ],
                ]])
            case PhoneRequest.lastTurn.rawValue:
                turnScopes.append(pid)
                sock.deliver(["t": "result", "id": id, "ok": true, "value": ["you": pid ?? "aggregate", "sentAt": Double(turnScopes.count * 1000)]])
            case PhoneRequest.conversationState.rawValue:
                stateScopes.append(pid)
                sock.deliver(["t": "result", "id": id, "ok": true, "value": ["busy": false]])
            case PhoneRequest.conversation.rawValue:
                sock.deliver(["t": "result", "id": id, "ok": true, "value": ["rounds": [], "more": false]])
            default:
                sock.deliver(["t": "result", "id": id, "ok": true, "value": [:]])
            }
        }
        session.testSocketProvider = { socket }
        defer { session.stop() }
        session.start()

        try await waitUntil { session.contact == "in-reach" && session.board != nil && session.lastTurn?.you == "p-1" }
        #expect(session.projectFocus == "p-1")

        // Full non-replayed board push removes p-1: saved focus clears to nil and refreshes aggregate once.
        let turnsBeforePush = turnScopes.count
        let statesBeforePush = stateScopes.count
        socket.deliver(["t": "push", "seq": 2, "channel": "inf:tasks", "payload": [
            "seq": 2,
            "tasks": [],
            "projects": [
                ["id": "global", "key": "GLB", "name": "Global", "archived": false],
                ["id": "p-2", "key": "TWO", "name": "Two", "archived": false],
            ],
        ]])
        try await waitUntil {
            session.projectFocus == nil && session.savedProjectFocus == nil && session.lastTurn?.you == "aggregate"
                && turnScopes.count > turnsBeforePush && stateScopes.count > statesBeforePush
        }
        try await Task.sleep(for: .milliseconds(50))
        #expect(turnScopes.count == turnsBeforePush + 1)
        #expect(stateScopes.count == statesBeforePush + 1)
        #expect(turnScopes.last == .some(nil))

        // Focus p-2, wait for settle, then archive p-2 via board delta.
        session.savedProjectFocus = "p-2"
        try await waitUntil { session.lastTurn?.you == "p-2" }
        let turnsBeforeDelta = turnScopes.count
        let statesBeforeDelta = stateScopes.count
        socket.deliver(["t": "push", "seq": 3, "channel": "inf:tasks:delta", "payload": [
            "baseSeq": 2,
            "seq": 3,
            "projects": [
                ["id": "global", "key": "GLB", "name": "Global", "archived": false],
                ["id": "p-2", "key": "TWO", "name": "Two", "archived": true],
            ],
        ]])
        try await waitUntil {
            session.projectFocus == nil && session.savedProjectFocus == nil && session.lastTurn?.you == "aggregate"
                && turnScopes.count > turnsBeforeDelta && stateScopes.count > statesBeforeDelta
        }
        try await Task.sleep(for: .milliseconds(50))
        #expect(turnScopes.count == turnsBeforeDelta + 1)
        #expect(stateScopes.count == statesBeforeDelta + 1)
        #expect(session.contact == "in-reach")
    }

    @Test func nilToProjectPreservesAggregateScopeAndIgnoresDelayedAggregateReply() async throws {
        let mac = JoinedMac(addresses: ["127.0.0.1:9999"], pin: "pin-nilproj-\(UUID().uuidString)", deviceID: "dev-4", name: "Fake Mac")
        let session = ReadOnlySession(mac: mac, phone: nil, testSocketProvider: nil)
        var delayedAggregateTurnID: Int?
        var delayedAggregateStateID: Int?
        let socket = FakeServerSocket()
        socket.onInvoke = { id, channel, args, sock in
            let pid = (args.first as? [String: Any])?["projectId"] as? String
            switch channel {
            case PhoneContract.cards, PhoneContract.feed, PhoneRequest.computers.rawValue:
                sock.deliver(["t": "result", "id": id, "ok": true, "value": []])
            case PhoneRequest.firstRun.rawValue:
                sock.deliver(["t": "result", "id": id, "ok": true, "value": ["gateOpen": false, "welcomedAt": NSNull(), "firstTurnAt": 1]])
            case PhoneRequest.board.rawValue:
                sock.deliver(["t": "result", "id": id, "ok": true, "value": [
                    "seq": 1,
                    "tasks": [],
                    "projects": [
                        ["id": "global", "key": "GLB", "name": "Global", "archived": false],
                        ["id": "p-1", "key": "ONE", "name": "One", "archived": false],
                    ],
                ]])
            case PhoneRequest.lastTurn.rawValue:
                if pid == nil {
                    delayedAggregateTurnID = id
                } else {
                    sock.deliver(["t": "result", "id": id, "ok": true, "value": ["you": "Project 1", "sentAt": 2000]])
                }
            case PhoneRequest.conversationState.rawValue:
                if pid == nil {
                    delayedAggregateStateID = id
                } else {
                    sock.deliver(["t": "result", "id": id, "ok": true, "value": ["busy": true]])
                }
            case PhoneRequest.conversation.rawValue:
                sock.deliver(["t": "result", "id": id, "ok": true, "value": ["rounds": [], "more": false]])
            default:
                sock.deliver(["t": "result", "id": id, "ok": true, "value": [:]])
            }
        }
        session.testSocketProvider = { socket }
        defer { session.stop() }
        session.start()

        try await waitUntil { session.contact == "in-reach" && delayedAggregateTurnID != nil && delayedAggregateStateID != nil }
        // Switch nil -> p-1 while aggregate reads are in flight.
        session.savedProjectFocus = "p-1"
        try await waitUntil { session.lastTurn?.you == "Project 1" }

        // Deliver delayed aggregate replies for the old nil-focus requests; they must be ignored.
        if let turnID = delayedAggregateTurnID {
            socket.deliver(["t": "result", "id": turnID, "ok": true, "value": ["you": "Stale aggregate", "sentAt": 1000]])
        }
        if let stateID = delayedAggregateStateID {
            socket.deliver(["t": "result", "id": stateID, "ok": false, "error": ["message": "stale aggregate"]])
        }
        try await Task.sleep(for: .milliseconds(50))
        #expect(session.lastTurn?.you == "Project 1")
        #expect(session.contact == "in-reach")
    }

    private func waitUntil(_ ready: () -> Bool) async throws {
        let deadline = ContinuousClock.now + .seconds(5)
        while !ready() {
            guard ContinuousClock.now < deadline else { throw PhoneError.refused("Timed out") }
            try await Task.sleep(for: .milliseconds(20))
        }
    }
}
#endif
