import Foundation

/// INF-7418, piece 2 of INF-7404's approved plan (docs/ios.md, "Shortcuts"): what the three Shortcuts actions send and
/// say, apart from App Intents so the package's tests reach it. Message your first mate uses the phone's own pinned
/// connection; Check what's waiting and Open a waiting card read the Home Screen widget's record (`PhoneGlance`).
public enum PhoneShortcut {
    /// How long Message your first mate tries before it says nothing was sent. Apple documents no limit for an action;
    /// an Apple engineer's forum answer gives about 30 s, so this leaves half of it.
    public static let sendLimit: Duration = .seconds(15)
    /// How long Check what's waiting tries the computer before it answers from the record.
    public static let checkLimit: Duration = .seconds(8)
    /// How often a wait looks at the session again. A Shortcuts action lives seconds and the facts it waits on are not
    /// all observable (`ReadOnlySession.readsCurrent`), so it looks rather than observes.
    static let look: Duration = .milliseconds(100)

    public enum Sent: Equatable, Sendable {
        /// The computer accepted the message.
        case sent
        /// The computer was not reached within the limit; nothing left the phone.
        case outOfReach
        /// The message left the phone and no answer came back within the limit: it may or may not have arrived.
        case unconfirmed
        /// The computer, or the phone's own rule, refused it, with the words saying why.
        case refused(String)
        case noWords
        case tooLong
    }

    /// Sends `words` to the first mate once, as the message box sends words alone, and answers only once the computer
    /// accepted, refused, or `limit` passed. It never queues, keeps or sends the words again.
    @MainActor public static func send(_ words: String, on session: ReadOnlySession, within limit: Duration = sendLimit) async -> Sent {
        let trimmed = words.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return .noWords }
        guard words.utf16.count <= PhoneLimits.text else { return .tooLong }
        let deadline = ContinuousClock.now + limit
        guard await until(deadline, { session.canMessage }) else { return .outOfReach }
        // Reading only, words alone go as one plain string, the shape the computer lets through (`messages-while-reading`).
        let args: [Any] = session.canChange ? [["text": words, "images": [Any]()]] : [words]
        let intent = PhoneIntent.Kind.send(text: trimmed, before: PhoneTurnMark(session.lastTurn))
        let sending = Task { @MainActor () -> Sent in
            do { try await session.change(intent, .converse, args: args); return .sent }
            catch PhoneError.refused(let reason) { return .refused(reason) }
            // The session refuses before sending when contact went between the wait and the send.
            catch PhoneError.unavailable { return .outOfReach }
            catch { return .unconfirmed }
        }
        // Past the limit the send keeps its own course, so the session still settles what it showed; the action has
        // only stopped waiting for it.
        return await first(sending, orAt: deadline, .unconfirmed)
    }

    /// Waits until `ready` holds or `deadline` passes; true when it held.
    @MainActor public static func until(_ deadline: ContinuousClock.Instant, _ ready: @MainActor () -> Bool) async -> Bool {
        while !ready() {
            guard ContinuousClock.now < deadline, !Task.isCancelled else { return false }
            try? await Task.sleep(for: min(look, deadline - ContinuousClock.now))
        }
        return true
    }

    @MainActor private final class Once { var answered = false }

    @MainActor private static func first(_ task: Task<Sent, Never>, orAt deadline: ContinuousClock.Instant, _ late: Sent) async -> Sent {
        await withCheckedContinuation { (answer: CheckedContinuation<Sent, Never>) in
            let once = Once()
            Task { @MainActor in
                let sent = await task.value
                if !once.answered { once.answered = true; answer.resume(returning: sent) }
            }
            Task { @MainActor in
                try? await Task.sleep(until: deadline)
                if !once.answered { once.answered = true; answer.resume(returning: late) }
            }
        }
    }

    /// What a send says, naming the computer.
    public static func said(_ sent: Sent, computer: String) -> String {
        switch sent {
        case .sent: PhoneMessages.phoneShortcutSent(computer: computer)
        case .outOfReach: PhoneMessages.phoneShortcutOutOfReach(computer: computer)
        case .unconfirmed: PhoneMessages.phoneShortcutUnconfirmed(computer: computer)
        case .refused(let reason): reason
        case .noWords: PhoneMessages.phoneShortcutNoWords()
        case .tooLong: PhoneMessages.phoneComposerTooLong()
        }
    }

    /// What Check what's waiting says of the record: how many tasks wait and work, the waiting cards' titles, and, when
    /// the computer was not reached, that these facts are from the record's time. A record that names no computer says
    /// to open Orbist, as the widget does.
    public static func said(_ glance: PhoneGlance?, live: Bool, now: Date = Date()) -> String {
        guard let glance, let computer = glance.computer else { return PhoneMessages.phoneWidgetJoin() }
        var lines: [String] = []
        if !live {
            lines.append(PhoneMessages.phoneShortcutFrom(computer: computer.name,
                                                         time: PhoneFormats.since(Date(timeIntervalSince1970: glance.at), now: now)))
        }
        // As the widget lists them: while any task waits or any card is open (`GlanceFacts.waiting`).
        if glance.waiting > 0 || !glance.cards.isEmpty {
            lines.append(PhoneMessages.phoneShortcutWaiting(computer: computer.name, count: glance.waiting))
            var titles = glance.cards.map(\.title)
            let more = glance.open - glance.cards.count
            if more > 0 { titles.append(PhoneMessages.phoneShortcutMoreCards(count: more)) }
            if !titles.isEmpty { lines.append(PhoneMessages.phoneShortcutCards(cards: PhoneFormats.list(titles))) }
        } else {
            lines.append(PhoneMessages.phoneShortcutNothingWaiting(computer: computer.name))
        }
        lines.append(PhoneMessages.phoneShortcutWorking(count: glance.working))
        return lines.joined(separator: " ")
    }
}
