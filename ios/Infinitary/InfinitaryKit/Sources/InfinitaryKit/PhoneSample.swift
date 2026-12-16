import Foundation

/// The made-up computer the first screen offers beside the three ways in (docs/ios.md, "The sample"). It answers the
/// connection's frames on this phone, in the computer's own shapes, so the app's own views draw its cards, tasks and
/// Activity, and no server is involved. Answers and messages stay here: a card answered leaves the stack, a reply or a
/// message gets one fixed answer, and anything else the sample cannot do is refused in words that say so.
/// Its words come from the catalog, so the sample reads in the phone's language.
final class PhoneSampleHome: @unchecked Sendable {
    /// Where the session says it dialed; the computer's page shows no address for the sample.
    let address = "sample" // i18n-exempt: an address the session keeps, never shown
    let mac: JoinedMac
    private let lock = NSLock()
    private var cards: [[String: Any]]
    private var tasks: [[String: Any]]
    private var feed: [[String: Any]]
    private var rounds: [[String: Any]] = []
    private var roundScopes: [String: String] = [:]
    private var turn: [String: Any]?
    private var turnsByScope: [String: [String: Any]] = [:]
    private var seenConverseKeys: Set<String> = []
    private var threads: [String: [[String: Any]]] = [:]
    private var sequence = 0
    private var boardSeq = 1
    private var socket: PhoneSampleSocket?

    init(now: Date = Date()) {
        let name = PhoneMessages.phoneSampleComputer()
        // A pin no real computer has, since a real one is a key's 43 letters, so nothing kept under a pin meets it.
        mac = JoinedMac(addresses: [], pin: "sample", deviceID: "sample", name: name) // i18n-exempt: identifiers
        let at = now.timeIntervalSince1970 * 1000
        let minute = 60_000.0
        cards = Self.cards(at: at, minute: minute)
        tasks = Self.tasks(at: at, minute: minute)
        feed = Self.feed(at: at, minute: minute)
    }

    /// A new connection to the sample; the one before it ends.
    func connect() -> PhoneSampleSocket {
        let next = PhoneSampleSocket(home: self)
        let before = lock.withLock { () -> PhoneSampleSocket? in
            let before = socket; socket = next; return before
        }
        before?.cancel(with: .goingAway, reason: nil)
        return next
    }

    /// Reads one frame from the phone and answers it, as the computer would, on the socket it came on.
    func hear(_ text: String, on socket: PhoneSampleSocket) {
        guard let frame = (try? JSONSerialization.jsonObject(with: Data(text.utf8))) as? [String: Any] else { return }
        let answers: [[String: Any]] = lock.withLock {
            switch frame["t"] as? String {
            case "hello":
                return [["t": "welcome", "epoch": "sample", "seq": sequence, "catchUp": "reload", "access": "full",
                         "protocolVersion": PhoneContract.version, "name": mac.name,
                         "changes": [PhoneWorkspaceContract.orbistWorkspace, PhoneWorkspaceContract.orbistKeyedAsks],
                         "orbistPairingId": "sample-pairing"]]
            case "invoke":
                guard let id = frame["id"] as? Int, let channel = frame["channel"] as? String else { return [] }
                return invoke(id: id, channel: channel, args: frame["args"] as? [Any] ?? [])
            default:
                return []
            }
        }
        for answer in answers {
            guard let data = try? JSONSerialization.data(withJSONObject: answer), let text = String(data: data, encoding: .utf8) else { continue }
            socket.deliver(text)
        }
    }

    // MARK: Answers, read under `lock`.

    private func invoke(id: Int, channel: String, args: [Any]) -> [[String: Any]] {
        func result(_ value: Any) -> [String: Any] { ["t": "result", "id": id, "ok": true, "value": value] }
        let card = args.first as? String
        switch channel {
        case PhoneContract.cards: return [result(cards)]
        case PhoneContract.feed: return [result(feed)]
        case PhoneRequest.lastTurn.rawValue:
            if let projectId = (args.first as? [String: Any])?["projectId"] as? String {
                return [result(turnsByScope[projectId] ?? NSNull())]
            }
            return [result(turn ?? NSNull())]
        case PhoneRequest.firstRun.rawValue: return [result(["gateOpen": false, "welcomedAt": NSNull(), "firstTurnAt": 1])]
        case PhoneRequest.board.rawValue: return [result(board)]
        case PhoneRequest.conversation.rawValue:
            guard let query = args.first as? [String: Any], let limit = query["limit"] as? Int, limit > 0 else { break }
            let projectId = query["projectId"] as? String
            let scoped = projectId.map { id in rounds.filter { roundScopes[$0["id"] as? String ?? ""] == id } } ?? rounds
            var end = scoped.count
            if let before = query["before"] as? [String: Any], let cursor = before["id"] as? String {
                guard let index = scoped.firstIndex(where: { $0["id"] as? String == cursor }) else { break }
                end = index
            }
            return [result(["rounds": Array(scoped[..<end].suffix(limit).reversed()), "more": end > limit])]
        case PhoneRequest.conversationState.rawValue: return [result(["busy": false])]
        case PhoneRequest.computers.rawValue: return [result([["id": mac.deviceID, "name": mac.name, "inReach": true]])]
        case PhoneRequest.detail.rawValue:
            guard let task = tasks.first(where: { $0["id"] as? String == card }) else { break }
            return [result(task)]
        // A started task's Crewmate tab reads both; an empty transcript keeps it from saying the session is unreadable.
        case PhoneRequest.crew.rawValue: return [result(["taskId": card ?? "", "earlier": 0, "lines": [Any]()])]
        case PhoneRequest.live.rawValue: return [result(["text": "", "since": NSNull()])]
        case PhoneCardRequest.thread.rawValue:
            return [result(["cardId": card ?? "", "messages": threads[card ?? ""] ?? []])]
        case PhoneCardRequest.seen.rawValue, PhoneCardRequest.seenUpdate.rawValue:
            return [result([String: Any]())]
        case PhoneCardRequest.act.rawValue, PhoneCardRequest.close.rawValue, PhoneCardRequest.noteDone.rawValue:
            guard let card, let index = cards.firstIndex(where: { $0["id"] as? String == card }) else { break }
            let answered = cards.remove(at: index)
            var pushes = [push("inf:cards", cards)]
            if let task = answered["taskId"] as? String, finish(task) { pushes.append(push("inf:tasks", board)) }
            return [result([String: Any]())] + pushes
        case PhoneCardRequest.minimize.rawValue:
            guard let card, let index = cards.firstIndex(where: { $0["id"] as? String == card }) else { break }
            cards[index]["minimized"] = args.count > 1 ? (args[1] as? Bool ?? true) : true
            return [result([String: Any]()), push("inf:cards", cards)]
        case PhoneCardRequest.reply.rawValue:
            guard let card, let target = cards.first(where: { $0["id"] as? String == card }),
                  args.count > 1, let payload = args[1] as? [String: Any], let words = payload["text"] as? String,
                  words.utf16.count <= PhoneLimits.reply else { break }
            let notes = payload["notes"] as? [[String: Any]] ?? []
            let at = Date().timeIntervalSince1970 * 1000
            let answer: [String: Any] = ["who": target["author"] ?? "firstmate", "text": PhoneMessages.phoneSampleReply(), "at": at]
            threads[card, default: []] += [["who": "captain", "text": words, "at": at, "notes": notes], answer]
            let comments = notes.compactMap { note in
                let comment = note["comment"] as? String ?? ""
                return comment.isEmpty ? note["excerpt"] as? String : comment
            }
            let decision = (target["actions"] as? [Any])?.isEmpty == false
            let roundId = String(rounds.count)
            let taskScope = (target["taskId"] as? String).flatMap { taskId in
                tasks.first(where: { $0["id"] as? String == taskId })?["projectId"] as? String
            } ?? PhoneWorkspaceContract.globalProjectId
            roundScopes[roundId] = taskScope
            rounds.append(["id": roundId, "kind": "reply", "at": at, "answer": answer,
                           "you": ([words] + comments).filter { !$0.isEmpty }.joined(separator: "\n"),
                           "card": ["id": card, "title": target["title"] ?? "", "presentation": decision ? "decision" : "note"]])
            return [result([String: Any]()), push("inf:cards:thread", ["cardId": card, "messages": threads[card] ?? []])]
        case PhoneRequest.converse.rawValue:
            let payload = args.first as? [String: Any]
            let words = (args.first as? String) ?? (payload?["text"] as? String) ?? ""
            if let key = payload?["key"] as? String, !key.isEmpty {
                if seenConverseKeys.contains(key) {
                    return [result(["ok": true])]
                }
                seenConverseKeys.insert(key)
            }
            let scope = (payload?["focusedProjectId"] as? String) ?? PhoneWorkspaceContract.globalProjectId
            let at = Date().timeIntervalSince1970 * 1000
            let you = words.trimmingCharacters(in: .whitespacesAndNewlines)
            let reply = ["text": PhoneMessages.phoneSampleReply()]
            var previous: Any = NSNull()
            if let turn { previous = ["you": turn["you"] ?? "", "reply": turn["reply"] ?? NSNull()] }
            turn = ["you": you, "previous": previous, "sentAt": at, "reply": reply]
            var scopedPrevious: Any = NSNull()
            if let prior = turnsByScope[scope] { scopedPrevious = ["you": prior["you"] ?? "", "reply": prior["reply"] ?? NSNull()] }
            turnsByScope[scope] = ["you": you, "previous": scopedPrevious, "sentAt": at, "reply": reply]
            let roundId = String(rounds.count)
            roundScopes[roundId] = scope
            rounds.append(["id": roundId, "kind": "message", "at": at, "you": you, "reply": reply])
            return [result(["ok": true]), push("inf:event", ["type": "firstmate_reply", "projectId": scope])]
        default: break
        }
        return [["t": "result", "id": id, "ok": false, "error": ["message": PhoneMessages.phoneSampleRefused()]]]
    }

    private func push(_ channel: String, _ payload: Any) -> [String: Any] {
        sequence += 1
        return ["t": "push", "seq": sequence, "channel": channel, "payload": payload]
    }

    /// The task a card was about is done once the card is answered, as the crew would finish it.
    private func finish(_ id: String) -> Bool {
        guard let index = tasks.firstIndex(where: { $0["id"] as? String == id }) else { return false }
        tasks[index]["status"] = "done"; tasks[index]["activity"] = "idle"; tasks[index]["closedReason"] = "completed"
        tasks[index]["waitingCardId"] = NSNull(); tasks[index]["closedAt"] = Date().timeIntervalSince1970 * 1000
        boardSeq += 1
        return true
    }

    private var board: [String: Any] {
        ["seq": boardSeq, "tasks": tasks, "links": [Any](),
         "projects": [
            ["id": "p-sample", "key": "GDN", "name": PhoneMessages.phoneSampleProject(), "archived": false],
            ["id": "p-observatory", "key": "OBS", "name": "Observatory", "archived": false], // i18n-exempt: sample project name
         ]]
    }

    // MARK: The made-up work, in the phone's language.

    private static func cards(at now: Double, minute: Double) -> [[String: Any]] {
        [
            ["id": "sample-photo", "author": "firstmate", "taskId": "sample-1", "createdAt": now - 12 * minute,
             "title": PhoneMessages.phoneSampleCardPhotoTitle(), "body": paragraph(PhoneMessages.phoneSampleCardPhotoBody()),
             "actions": [["id": "sunflowers", "label": PhoneMessages.phoneSampleCardPhotoSunflowers(), "default": true],
                         ["id": "beds", "label": PhoneMessages.phoneSampleCardPhotoBeds()]]],
            ["id": "sample-friday", "author": "firstmate", "createdAt": now - 30 * minute,
             "title": PhoneMessages.phoneSampleCardFridayTitle(), "body": paragraph(PhoneMessages.phoneSampleCardFridayBody()),
             "actions": [["id": "friday", "label": PhoneMessages.phoneSampleCardFridayYes(), "default": true],
                         ["id": "monday", "label": PhoneMessages.phoneSampleCardFridayNo()]]],
            ["id": "sample-swap", "author": "crewmate", "taskId": "sample-2", "createdAt": now - 55 * minute,
             "title": PhoneMessages.phoneSampleCardSwapTitle(), "body": paragraph(PhoneMessages.phoneSampleCardSwapBody()),
             "actions": [Any]()],
        ]
    }

    private static func tasks(at now: Double, minute: Double) -> [[String: Any]] {
        func task(_ number: Int, _ title: String, status: String, activity: String, policy: String = "when-ready",
                  waiting: String? = nil, minutes: Double) -> [String: Any] {
            ["id": "sample-\(number)", "key": "GDN-\(number)", "projectId": "p-sample", "parentId": NSNull(), "kind": "work",
             "title": title, "goal": title, "priority": 2, "status": status, "activity": activity,
             "closedReason": status == "done" ? "completed" : NSNull(), "startPolicy": policy,
             "flags": ["blocked": false, "held": false, "needsYou": waiting != nil], "blockedBy": [String](),
             "children": ["total": 0, "closed": 0], "assignee": "crewmate", "waitingCardId": waiting ?? NSNull(),
             "createdAt": now - minutes * minute, "updatedAt": now - minutes / 2 * minute,
             "startedAt": status == "open" ? NSNull() : now - minutes / 2 * minute,
             "closedAt": status == "done" ? now - minutes / 3 * minute : NSNull()]
        }
        return [
            task(1, PhoneMessages.phoneSampleTaskPhoto(), status: "active", activity: "idle", waiting: "sample-photo", minutes: 90),
            task(2, PhoneMessages.phoneSampleTaskSwap(), status: "done", activity: "idle", minutes: 180),
            task(3, PhoneMessages.phoneSampleTaskNewsletter(), status: "active", activity: "running", minutes: 40),
            task(4, PhoneMessages.phoneSampleTaskContact(), status: "open", activity: "idle", policy: "on-request", minutes: 20),
        ]
    }

    private static func feed(at now: Double, minute: Double) -> [[String: Any]] {
        [
            ["kind": "task_event", "taskKey": "GDN-4", "text": PhoneMessages.phoneSampleLineContact(), "at": now - 20 * minute],
            ["kind": "task_event", "taskKey": "GDN-3", "text": PhoneMessages.phoneSampleLineNewsletter(), "at": now - 25 * minute],
            ["kind": "firstmate_note", "text": PhoneMessages.phoneSampleLinePhoto(), "at": now - 12 * minute],
            ["kind": "task_event", "taskKey": "GDN-2", "text": PhoneMessages.phoneSampleLineSwap(), "at": now - 60 * minute],
        ].sorted { ($0["at"] as? Double ?? 0) > ($1["at"] as? Double ?? 0) }
    }

    private static func paragraph(_ words: String) -> String {
        let escaped = words.replacingOccurrences(of: "&", with: "&amp;").replacingOccurrences(of: "<", with: "&lt;")
        return "<p>\(escaped)</p>"
    }
}

/// The sample's connection: frames the session sends are answered by `PhoneSampleHome`, and its answers wait here
/// for the session's one reader, in order.
final class PhoneSampleSocket: PhoneSocket, @unchecked Sendable {
    private weak var home: PhoneSampleHome?
    private let lock = NSLock()
    private var queued: [String] = []
    private var reader: CheckedContinuation<URLSessionWebSocketTask.Message, Error>?
    private var ended = false

    init(home: PhoneSampleHome) { self.home = home }

    func send(_ message: URLSessionWebSocketTask.Message) async throws {
        guard !lock.withLock({ ended }) else { throw URLError(.networkConnectionLost) }
        guard case .string(let text) = message else { return }
        home?.hear(text, on: self)
    }

    func receive() async throws -> URLSessionWebSocketTask.Message {
        try await withCheckedThrowingContinuation { continuation in
            lock.lock()
            if ended { lock.unlock(); continuation.resume(throwing: URLError(.networkConnectionLost)); return }
            if !queued.isEmpty {
                let text = queued.removeFirst(); lock.unlock()
                continuation.resume(returning: .string(text)); return
            }
            reader = continuation
            lock.unlock()
        }
    }

    func deliver(_ text: String) {
        lock.lock()
        guard !ended else { lock.unlock(); return }
        if let waiting = reader {
            reader = nil; lock.unlock()
            waiting.resume(returning: .string(text))
        } else {
            queued.append(text); lock.unlock()
        }
    }

    func sendPing(pongReceiveHandler: @escaping @Sendable (Error?) -> Void) {
        let ended = lock.withLock { self.ended }
        pongReceiveHandler(ended ? URLError(.networkConnectionLost) : nil)
    }

    func cancel(with closeCode: URLSessionWebSocketTask.CloseCode, reason: Data?) {
        lock.lock()
        ended = true
        let waiting = reader; reader = nil; queued = []
        lock.unlock()
        waiting?.resume(throwing: URLError(.networkConnectionLost))
    }

    var closeCode: URLSessionWebSocketTask.CloseCode { .invalid }
}
