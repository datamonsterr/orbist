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

        /// The first argument of every invoke this socket was sent on `channel`, in order (empty when it had none).
        func invokes(_ channel: String) -> [[String: Any]] {
            lock.withLock {
                sentFrames
                    .filter { $0["t"] as? String == "invoke" && $0["channel"] as? String == channel }
                    .map { ($0["args"] as? [Any])?.first as? [String: Any] ?? [:] }
            }
        }

        /// The scope of every invoke sent on `channel`: its `projectId`, nil for the aggregate (All projects) scope.
        func scopes(_ channel: String) -> [String?] {
            invokes(channel).map { $0["projectId"] as? String }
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

    /// A saved focus defers the scoped reads until the first board says whether the project still holds, so before the
    /// board the session is not in reach and nothing that would read or send for the aggregate scope leaves the phone.
    @Test func preBoardConverseAskDoesNotSilentlyWidenWhenFocusSaved() async throws {
        let pin = "pin-preboard-\(UUID().uuidString)"
        PhoneProjectFocus.save("p-1", computer: pin)
        defer { PhoneProjectFocus.save(nil, computer: pin) }

        let mac = JoinedMac(addresses: ["127.0.0.1:9999"], pin: pin, deviceID: "dev-pre", name: "Fake Mac")
        let session = ReadOnlySession(mac: mac, phone: nil, testSocketProvider: nil)
        var pendingBoardId: Int?
        let socket = FakeServerSocket()
        socket.onInvoke = { id, channel, args, sock in
            let pid = (args.first as? [String: Any])?["projectId"] as? String
            switch channel {
            case PhoneContract.cards, PhoneContract.feed, PhoneRequest.computers.rawValue:
                sock.deliver(["t": "result", "id": id, "ok": true, "value": []])
            case PhoneRequest.firstRun.rawValue:
                sock.deliver(["t": "result", "id": id, "ok": true, "value": ["gateOpen": false, "welcomedAt": NSNull(), "firstTurnAt": 1]])
            case PhoneRequest.board.rawValue:
                // Held until the test releases it.
                pendingBoardId = id
            case PhoneRequest.lastTurn.rawValue:
                sock.deliver(["t": "result", "id": id, "ok": true, "value": ["you": pid.map { "Scoped \($0)" } ?? "Aggregate leak", "sentAt": 1000]])
            case PhoneRequest.conversationState.rawValue:
                sock.deliver(["t": "result", "id": id, "ok": true, "value": ["busy": false]])
            case PhoneRequest.conversation.rawValue:
                sock.deliver(["t": "result", "id": id, "ok": true, "value": ["rounds": [], "more": false]])
            case PhoneRequest.converse.rawValue:
                sock.deliver(["t": "result", "id": id, "ok": true, "value": ["ok": true]])
            default:
                sock.deliver(["t": "result", "id": id, "ok": true, "value": [:]])
            }
        }
        var dials = 0
        session.testSocketProvider = { dials += 1; return socket }
        defer { session.stop() }
        session.start()

        // The board is the last initial read sent. The scoped reads wait for it, so contact cannot reach yet.
        try await waitUntil { pendingBoardId != nil }
        #expect(session.contact == "reaching")
        #expect(session.board == nil)
        #expect(session.conversationFocus == nil)
        #expect(socket.invokes(PhoneRequest.lastTurn.rawValue).isEmpty)
        #expect(socket.invokes(PhoneRequest.conversationState.rawValue).isEmpty)

        // An ask or a conversation read for the pre-board (aggregate) focus is refused and never transmitted.
        await expectUnavailable {
            _ = try await session.request(
                .converse,
                args: [PhoneScopedQuery.conversePayload(text: "Pre-board", focusedProjectId: session.conversationFocus)],
                as: PhoneJSON.self
            )
        }
        await expectUnavailable {
            _ = try await session.readConversation(limit: 20, projectId: session.conversationFocus)
        }
        #expect(socket.invokes(PhoneRequest.converse.rawValue).isEmpty)
        #expect(socket.invokes(PhoneRequest.conversation.rawValue).isEmpty)

        // The board arrives with the saved project: the focus holds, the scoped reads follow and contact reaches.
        let boardId = try #require(pendingBoardId)
        socket.deliver(["t": "result", "id": boardId, "ok": true, "value": [
            "seq": 1,
            "tasks": [],
            "projects": [
                ["id": "global", "key": "GLB", "name": "Global", "archived": false],
                ["id": "p-1", "key": "ONE", "name": "One", "archived": false],
            ],
        ]])
        try await waitUntil { session.contact == "in-reach" && session.board != nil && session.lastTurn?.you == "Scoped p-1" }
        #expect(session.projectFocus == "p-1")
        #expect(session.conversationFocus == "p-1")

        // A legitimate scoped ask now goes out once, for the project.
        let answer = try await session.request(
            .converse,
            args: [PhoneScopedQuery.conversePayload(text: "Scoped", focusedProjectId: session.conversationFocus)],
            as: PhoneJSON.self
        )
        #expect(answer["ok"] == .bool(true))
        let converses = socket.invokes(PhoneRequest.converse.rawValue)
        #expect(converses.count == 1)
        #expect(converses.first?["focusedProjectId"] as? String == "p-1")
        #expect(converses.first?["text"] as? String == "Scoped")

        // Nothing was ever read for the aggregate scope.
        let turnScopes = socket.scopes(PhoneRequest.lastTurn.rawValue)
        let stateScopes = socket.scopes(PhoneRequest.conversationState.rawValue)
        #expect(!turnScopes.isEmpty && turnScopes.allSatisfy { $0 == "p-1" })
        #expect(!stateScopes.isEmpty && stateScopes.allSatisfy { $0 == "p-1" })
        #expect(socket.scopes(PhoneRequest.conversation.rawValue).allSatisfy { $0 == "p-1" })
        #expect(dials == 1)
    }

    @Test func refusedScopedReadDoesNotDropSocketAndNilFocusRefreshesOnScopedEvents() async throws {
        let mac = JoinedMac(addresses: ["127.0.0.1:9999"], pin: "pin-events-\(UUID().uuidString)", deviceID: "dev-2", name: "Fake Mac")
        let session = ReadOnlySession(mac: mac, phone: nil, testSocketProvider: nil)
        var aggregateTurns = 0
        var lastAggregateTurn: String?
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
                if pid == "p-1" {
                    sock.deliver(["t": "result", "id": id, "ok": false, "error": ["message": "scope gone"]])
                } else {
                    aggregateTurns += 1
                    let you = "Turn \(aggregateTurns)"
                    lastAggregateTurn = you
                    sock.deliver(["t": "result", "id": id, "ok": true, "value": ["you": you, "sentAt": Double(aggregateTurns * 1000)]])
                }
            case PhoneRequest.conversationState.rawValue:
                // Answered by scope alone, whatever was asked before: p-1 is busy, the aggregate scope idle.
                sock.deliver(["t": "result", "id": id, "ok": true, "value": ["busy": pid == "p-1"]])
            case PhoneRequest.conversation.rawValue:
                sock.deliver(["t": "result", "id": id, "ok": true, "value": ["rounds": [], "more": false]])
            default:
                sock.deliver(["t": "result", "id": id, "ok": true, "value": [:]])
            }
        }
        var dials = 0
        session.testSocketProvider = { dials += 1; return socket }
        defer { session.stop() }
        session.start()

        try await waitUntil { session.contact == "in-reach" && session.board != nil && session.lastTurn != nil }
        #expect(session.lastTurn?.you == lastAggregateTurn)
        #expect(!session.firstmateBusy)
        let lastTurn = PhoneRequest.lastTurn.rawValue, state = PhoneRequest.conversationState.rawValue

        // Scoped refusal must be requested and processed without dropping the socket.
        session.savedProjectFocus = "p-1"
        try await waitUntil {
            socket.scopes(lastTurn).contains("p-1") && socket.scopes(state).contains("p-1") && session.firstmateBusy
        }
        // The refusal was delivered before this read's reply, so it has been handled when this returns.
        let stateAfterRefusal = try await session.request(.conversationState, args: [["projectId": "p-1"]], as: PhoneJSON.self)
        #expect(stateAfterRefusal["busy"] == .bool(true))
        #expect(session.lastTurn == nil)
        #expect(session.firstmateBusy)
        #expect(socket.scopes(lastTurn).filter { $0 == "p-1" }.count == 1)
        #expect(session.contact == "in-reach")
        #expect(dials == 1)

        // Return to All projects (nil focus): the aggregate reads come back and settle.
        let turnsBeforeReset = socket.scopes(lastTurn).count
        let statesBeforeReset = socket.scopes(state).count
        session.savedProjectFocus = nil
        try await waitUntil {
            socket.scopes(lastTurn).count > turnsBeforeReset && socket.scopes(state).count > statesBeforeReset
                && session.lastTurn != nil && session.lastTurn?.you == lastAggregateTurn
        }
        try await roundTrip(session)
        #expect(!session.firstmateBusy)
        #expect(socket.scopes(lastTurn).dropFirst(turnsBeforeReset).allSatisfy { $0 == nil })
        #expect(socket.scopes(state).dropFirst(statesBeforeReset).allSatisfy { $0 == nil })

        // Under All projects, a reply and an idle state for one project re-read the aggregate scope.
        let turnsBeforeEvents = socket.scopes(lastTurn).count
        let statesBeforeEvents = socket.scopes(state).count
        let turnBeforeEvents = lastAggregateTurn
        socket.deliver(["t": "push", "seq": 2, "channel": "inf:event", "payload": ["type": "firstmate_reply", "projectId": "p-1"]])
        socket.deliver(["t": "push", "seq": 3, "channel": "inf:event", "payload": ["type": "firstmate_state", "projectId": "p-1", "busy": false]])
        try await waitUntil {
            socket.scopes(lastTurn).count > turnsBeforeEvents && socket.scopes(state).count > statesBeforeEvents
                && lastAggregateTurn != turnBeforeEvents && session.lastTurn?.you == lastAggregateTurn
        }
        try await roundTrip(session)
        #expect(Array(socket.scopes(lastTurn).dropFirst(turnsBeforeEvents)) == [nil])
        #expect(socket.scopes(state).dropFirst(statesBeforeEvents).allSatisfy { $0 == nil })
        #expect(!session.firstmateBusy)
        #expect(session.contact == "in-reach")
        #expect(dials == 1)
    }

    @Test func staleFocusClearsOnFullBoardPushAndDeltaWithoutDuplicatedRefresh() async throws {
        let pin = "pin-push-\(UUID().uuidString)"
        PhoneProjectFocus.save("p-1", computer: pin)
        defer { PhoneProjectFocus.save(nil, computer: pin) }

        let mac = JoinedMac(addresses: ["127.0.0.1:9999"], pin: pin, deviceID: "dev-3", name: "Fake Mac")
        let session = ReadOnlySession(mac: mac, phone: nil, testSocketProvider: nil)
        var turnsRead = 0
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
                turnsRead += 1
                sock.deliver(["t": "result", "id": id, "ok": true, "value": ["you": pid ?? "aggregate", "sentAt": Double(turnsRead * 1000)]])
            case PhoneRequest.conversationState.rawValue:
                sock.deliver(["t": "result", "id": id, "ok": true, "value": ["busy": false]])
            case PhoneRequest.conversation.rawValue:
                sock.deliver(["t": "result", "id": id, "ok": true, "value": ["rounds": [], "more": false]])
            default:
                sock.deliver(["t": "result", "id": id, "ok": true, "value": [:]])
            }
        }
        var dials = 0
        session.testSocketProvider = { dials += 1; return socket }
        defer { session.stop() }
        session.start()
        let lastTurn = PhoneRequest.lastTurn.rawValue, state = PhoneRequest.conversationState.rawValue

        try await waitUntil { session.contact == "in-reach" && session.board != nil && session.lastTurn?.you == "p-1" }
        #expect(session.projectFocus == "p-1")
        // The saved focus held on the first board, so nothing was read for the aggregate scope.
        #expect(!socket.scopes(lastTurn).isEmpty && socket.scopes(lastTurn).allSatisfy { $0 == "p-1" })
        #expect(!socket.scopes(state).isEmpty && socket.scopes(state).allSatisfy { $0 == "p-1" })

        // A full, live board push (frame seq 2 after the welcome's 1, board seq 2) removes p-1: the saved focus clears
        // to nil, on disk too, and the aggregate scope is read exactly once.
        let turnsBeforePush = socket.scopes(lastTurn).count
        let statesBeforePush = socket.scopes(state).count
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
                && socket.scopes(state).count > statesBeforePush
        }
        // Every read the push caused was sent before this one, so its count is final when this returns.
        try await roundTrip(session)
        #expect(Array(socket.scopes(lastTurn).dropFirst(turnsBeforePush)) == [nil])
        #expect(Array(socket.scopes(state).dropFirst(statesBeforePush)) == [nil])
        #expect(PhoneProjectFocus.saved(computer: pin) == nil)
        #expect(session.board?.seq == 2)

        // Focus p-2 and let its scoped reads settle.
        session.savedProjectFocus = "p-2"
        try await waitUntil { session.lastTurn?.you == "p-2" && socket.scopes(state).last == .some("p-2") }
        try await roundTrip(session)
        #expect(Array(socket.scopes(lastTurn).dropFirst(turnsBeforePush + 1)) == ["p-2"])
        #expect(Array(socket.scopes(state).dropFirst(statesBeforePush + 1)) == ["p-2"])

        // A live delta in the contract's shape (taskBoardDeltaSchema: upserts, removed, projects, links) on board seq 2
        // archives p-2: the focus clears and the aggregate scope is read exactly once, with no board resync.
        let turnsBeforeDelta = socket.scopes(lastTurn).count
        let statesBeforeDelta = socket.scopes(state).count
        socket.deliver(["t": "push", "seq": 3, "channel": "inf:tasks:delta", "payload": [
            "baseSeq": 2,
            "seq": 3,
            "upserts": [],
            "removed": [],
            "projects": [
                ["id": "global", "key": "GLB", "name": "Global", "archived": false],
                ["id": "p-2", "key": "TWO", "name": "Two", "archived": true],
            ],
            "links": ["added": [], "removed": []],
        ]])
        try await waitUntil {
            session.projectFocus == nil && session.savedProjectFocus == nil && session.lastTurn?.you == "aggregate"
                && socket.scopes(state).count > statesBeforeDelta
        }
        try await roundTrip(session)
        #expect(Array(socket.scopes(lastTurn).dropFirst(turnsBeforeDelta)) == [nil])
        #expect(Array(socket.scopes(state).dropFirst(statesBeforeDelta)) == [nil])
        #expect(PhoneProjectFocus.saved(computer: pin) == nil)
        #expect(session.board?.seq == 3)
        #expect(socket.invokes(PhoneRequest.board.rawValue).count == 1)
        #expect(session.contact == "in-reach")
        #expect(dials == 1)
    }

    /// The handshake's aggregate reads are answered (contact needs them to reach); a later aggregate re-read in reach is
    /// left unanswered across a switch to p-1, and its late answers, a newer turn and a refusal, change nothing.
    @Test func nilToProjectPreservesAggregateScopeAndIgnoresDelayedAggregateReply() async throws {
        let mac = JoinedMac(addresses: ["127.0.0.1:9999"], pin: "pin-nilproj-\(UUID().uuidString)", deviceID: "dev-4", name: "Fake Mac")
        let session = ReadOnlySession(mac: mac, phone: nil, testSocketProvider: nil)
        var holdAggregate = false
        var heldTurnIDs: [Int] = []
        var heldStateIDs: [Int] = []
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
                if pid == nil && holdAggregate {
                    heldTurnIDs.append(id)
                } else {
                    sock.deliver(["t": "result", "id": id, "ok": true, "value": ["you": pid == nil ? "Aggregate" : "Project 1", "sentAt": 2000]])
                }
            case PhoneRequest.conversationState.rawValue:
                if pid == nil && holdAggregate {
                    heldStateIDs.append(id)
                } else {
                    sock.deliver(["t": "result", "id": id, "ok": true, "value": ["busy": pid == "p-1"]])
                }
            case PhoneRequest.conversation.rawValue:
                sock.deliver(["t": "result", "id": id, "ok": true, "value": ["rounds": [], "more": false]])
            default:
                sock.deliver(["t": "result", "id": id, "ok": true, "value": [:]])
            }
        }
        var dials = 0
        session.testSocketProvider = { dials += 1; return socket }
        defer { session.stop() }
        session.start()
        let lastTurn = PhoneRequest.lastTurn.rawValue, state = PhoneRequest.conversationState.rawValue

        try await waitUntil { session.contact == "in-reach" && session.board != nil && session.lastTurn?.you == "Aggregate" }
        #expect(session.conversationFocus == nil)
        #expect(!session.firstmateBusy)

        // In reach, a conversation event under All projects re-reads the aggregate scope; the computer is slow to answer.
        holdAggregate = true
        socket.deliver(["t": "push", "seq": 2, "channel": "inf:event", "payload": ["type": "firstmate_reply"]])
        try await waitUntil { !heldTurnIDs.isEmpty && !heldStateIDs.isEmpty }
        #expect(session.contact == "in-reach")

        // Switch nil -> p-1 while those aggregate reads are in flight.
        let turnsBeforeSwitch = socket.scopes(lastTurn).count
        let statesBeforeSwitch = socket.scopes(state).count
        session.savedProjectFocus = "p-1"
        try await waitUntil { session.lastTurn?.you == "Project 1" && session.firstmateBusy }
        #expect(session.conversationFocus == "p-1")

        // The delayed aggregate answers arrive: a newer turn and a refusal. Both are stale and must change nothing.
        for id in heldTurnIDs {
            socket.deliver(["t": "result", "id": id, "ok": true, "value": ["you": "Stale aggregate", "sentAt": 3000]])
        }
        for id in heldStateIDs {
            socket.deliver(["t": "result", "id": id, "ok": false, "error": ["message": "stale aggregate"]])
        }
        // Those answers precede this read's in the socket, so they have been handled when it returns.
        try await roundTrip(session)
        #expect(session.lastTurn?.you == "Project 1")
        #expect(session.firstmateBusy)
        #expect(session.conversationFocus == "p-1")
        #expect(session.contact == "in-reach")
        #expect(dials == 1)
        // After the switch only the project was read.
        let turnsAfterSwitch = Array(socket.scopes(lastTurn).dropFirst(turnsBeforeSwitch))
        let statesAfterSwitch = Array(socket.scopes(state).dropFirst(statesBeforeSwitch))
        #expect(!turnsAfterSwitch.isEmpty && turnsAfterSwitch.allSatisfy { $0 == "p-1" })
        #expect(!statesAfterSwitch.isEmpty && statesAfterSwitch.allSatisfy { $0 == "p-1" })
    }

    private func waitUntil(_ ready: () -> Bool) async throws {
        let deadline = ContinuousClock.now + .seconds(5)
        while !ready() {
            guard ContinuousClock.now < deadline else { throw PhoneError.refused("Timed out") }
            try await Task.sleep(for: .milliseconds(20))
        }
    }

    /// A read through the same socket: the fake answers in order and the session handles frames in order, so every
    /// frame delivered, and every invoke sent, before this one has been handled when it returns.
    private func roundTrip(_ session: ReadOnlySession) async throws {
        _ = try await session.request(.firstRun, as: PhoneJSON.self)
    }

    private func expectUnavailable(_ body: () async throws -> Void) async {
        do {
            try await body()
            Issue.record("Expected PhoneError.unavailable, but the call went through")
        } catch PhoneError.unavailable {
        } catch {
            Issue.record("Expected PhoneError.unavailable, got \(error)")
        }
    }
}
#endif
