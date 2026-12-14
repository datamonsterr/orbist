@_exported import InfinitaryGlance
import Foundation

/// INF-7417: the widget's record made from what Home shows (docs/ios.md, "The Home Screen widget").
extension PhoneGlance {
    /// The record for `computer` from its board and its open stack. The counts are `PhoneProjectFocus.pills(board)`'s
    /// totals, every project on the computer whatever the phone's project focus, so they match the Filter's All
    /// projects; the cards are the open stack in Home's order, minimized ones left out as Home leaves them out, and
    /// answered or author-ended ones too: Home keeps such a card until it is put aside, but it waits on nothing of the
    /// captain's (`PhoneConversation.waiting`). The working tasks are the ones the working count counts, working now by
    /// their row's ember mark (`PhoneProjectFocus.light`), the most recently written first: an idle one, a checks wait
    /// included, and one resting at Working's end, waiting on others or put off by you, are left out of both.
    public static func of(computer: Computer, board: PhoneBoard, stack: [PhoneCard], at: Date, colors: Colors?) -> PhoneGlance {
        let pills = PhoneProjectFocus.pills(board)
        let tasks = Dictionary(board.tasks.map { ($0.id, $0) }, uniquingKeysWith: { first, _ in first })
        let projects = Dictionary(board.projects.map { ($0.id, $0.name) }, uniquingKeysWith: { first, _ in first })
        let waiting = stack.filter { !$0.isPast && $0.value["ended"] == .null }
        let cards = waiting.prefix(cardLimit).map { card -> Card in
            let task = card.taskID.flatMap { tasks[$0] }
            return Card(id: card.id, task: card.taskID, key: task?.key, title: card.title, ask: ask(card),
                        project: task.flatMap { projects[$0.projectId] })
        }
        // Tasks written at the same moment keep the board's order, so the widget's rows hold still between writes.
        let working = board.tasks.enumerated().filter { PhoneProjectFocus.light($0.element) == .now }
            .sorted { a, b in
                let at = (a.element.updatedAt ?? a.element.createdAt, b.element.updatedAt ?? b.element.createdAt)
                return at.0 != at.1 ? at.0 > at.1 : a.offset < b.offset
            }
            .prefix(taskLimit).map { Task(id: $0.element.id, key: $0.element.key, title: $0.element.title) }
        return PhoneGlance(computer: computer, at: at.timeIntervalSince1970, waiting: pills.waiting, working: pills.working,
                           open: waiting.count, cards: Array(cards), tasks: Array(working), colors: colors)
    }

    /// What a card asks: a merge, a choice among its buttons, or nothing but to be read.
    static func ask(_ card: PhoneCard) -> Ask {
        if card.actions.contains(where: { $0["effect"]["kind"].text == "merge" }) { return .merge }
        return card.actions.isEmpty ? .note : .decision
    }
}
