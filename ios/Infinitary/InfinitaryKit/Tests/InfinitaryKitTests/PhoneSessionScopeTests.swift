#if os(macOS)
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
        private(set) var sentFrames: [[String: Any]] = []
        var onInvoke: ((_ id: Int, _ channel: String, _ args: [Any], _ socket: FakeServerSocket) -> Void)?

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
                onInvoke?(id, channel, frame["args"] as? [Any] ?? [], self)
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
            case PhoneContract.cards:
                sock.deliver(["t": "result", "id": id, "ok": true, "value": []])
            case PhoneContract.feed:
                sock.deliver(["t": "result", "id": id, "ok": true, "value": []])
            case PhoneRequest.firstRun.rawValue:
                sock.deliver(["t": "result", "id": id, "ok": true, "value": ["gateOpen": false, "welcomedAt": NSNull(), "firstTurnAt": 1]])
            case PhoneRequest.computers.rawValue:
                sock.deliver(["t": "result", "id": id, "ok": true, "value": []])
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

    @Test func refusedScopedReadDoesNotDropSocketAndNilFocusRefreshesOnScopedEvents() async throws {
        let mac = JoinedMac(addresses: ["127.0.0.1:9999"], pin: "pin-events-\(UUID().uuidString)", deviceID: "dev-2", name: "Fake Mac")
        let session = ReadOnlySession(mac: mac, phone: nil, testSocketProvider: nil)
        var turnCount = 0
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

        try await waitUntil { session.contact == "in-reach" }
        // Scoped refusal must not drop the socket.
        session.savedProjectFocus = "p-1"
        try await waitUntil { session.lastTurn == nil }
        #expect(session.contact == "in-reach")

        // Return to All projects (nil focus): scoped firstmate_reply must refresh lastTurn, and scoped busy:false must re-read aggregate state.
        session.savedProjectFocus = nil
        let beforeTurn = turnCount
        let beforeState = stateCount
        socket.deliver(["t": "push", "seq": 2, "channel": "inf:event", "payload": ["type": "firstmate_reply", "projectId": "p-1"]])
        socket.deliver(["t": "push", "seq": 3, "channel": "inf:event", "payload": ["type": "firstmate_state", "projectId": "p-1", "busy": false]])
        try await waitUntil { turnCount > beforeTurn && stateCount > beforeState }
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
