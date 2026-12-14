import Foundation

/// One card's arrival: a new card, or its author's answer to the captain's reply.
public struct PhoneNotice: Equatable, Sendable {
    public let cardID: String
    public let title: String
    public let reply: Bool
}

extension PhoneCard {
    public var dueForAlert: Bool { awaiting == nil && !minimized && !isPast && !currentUpdateSeen }
}

/// Per authenticated session. Remember even suppressed cards so reconnects and setting changes stay quiet.
struct LiveCardArrivals {
    private struct Key: Hashable {
        let id: String
        let lifecycle: String?
    }
    private var learned: Set<Key> = []

    mutating func observe(_ cards: [PhoneCard], live: Bool) -> [PhoneCard] {
        cards.filter { card in
            learned.insert(Key(id: card.id, lifecycle: card.lifecycleID)).inserted && live && card.dueForAlert
        }
    }
}
