import Foundation

/// Portable conversation history, search, paging, cache restore, and stale-async-result guard.
public struct PhoneConversationHistory: Sendable, Equatable {
    public var searchQuery: String = ""
    public private(set) var rounds: [PhoneConversationRound] = []
    public private(set) var more: Bool = false
    public private(set) var read: Bool = false
    public private(set) var partial: Bool = false
    public var readingEarlier: Bool = false
    public private(set) var readAt: PhoneLastTurn?
    public private(set) var readFor: String?
    public private(set) var homeKey: String?

    public init() {}

    public var isSearching: Bool {
        !searchQuery.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
    }

    public var canLoadEarlier: Bool {
        more && !partial
    }

    public func shown(_ turn: PhoneLastTurn?) -> [PhoneConversationRound] {
        PhoneConversation.strip(turn: turn, page: read && !partial ? rounds : nil, readAt: readAt, count: .max)
    }

    public func filteredRounds(_ turn: PhoneLastTurn?) -> [PhoneConversationRound] {
        PhoneConversation.matchingRounds(shown(turn), query: searchQuery)
    }

    public mutating func activateScope(homeKey: String, focus: String?, cached: PhoneConversationCache.Entry?) {
        guard self.homeKey != homeKey || self.readFor != focus else { return }
        searchQuery = ""
        self.homeKey = homeKey
        readFor = focus
        readingEarlier = false
        if let cached {
            rounds = cached.rounds
            more = cached.more
            read = cached.read
            partial = cached.partial
            readAt = cached.readAt
        } else {
            rounds = []
            more = false
            read = false
            partial = false
            readAt = nil
        }
    }

    public mutating func applyReadNewest(
        page: PhoneConversationPage,
        turnBefore: PhoneLastTurn?,
        currentTurn: PhoneLastTurn?,
        focusAtStart: String?,
        currentFocus: String?,
        homeAtStart: String,
        currentHome: String
    ) -> PhoneConversationCache.Entry? {
        guard PhoneConversation.sentSince(turnBefore, currentTurn) == 0,
              focusAtStart == currentFocus,
              homeAtStart == currentHome else {
            return nil
        }
        readAt = currentTurn
        let kept = read && !partial && readFor == currentFocus && homeKey == currentHome
        let deeper = kept && rounds.count > page.rounds.count
        rounds = kept ? PhoneConversation.merged(rounds, page.rounds) : page.rounds
        if !deeper { more = page.more }
        read = true
        partial = false
        readFor = currentFocus
        homeKey = currentHome
        return cacheEntry()
    }

    public mutating func applyReadNewestFailure(
        partialError: Bool,
        focusAtStart: String?,
        currentFocus: String?,
        homeAtStart: String,
        currentHome: String
    ) -> PhoneConversationCache.Entry? {
        guard partialError,
              focusAtStart == currentFocus,
              homeAtStart == currentHome else {
            return nil
        }
        guard !read || partial || readFor != currentFocus || homeKey != currentHome else {
            return nil
        }
        read = true
        partial = true
        rounds = []
        more = false
        readFor = currentFocus
        homeKey = currentHome
        return cacheEntry()
    }

    public mutating func applyReadEarlier(
        page: PhoneConversationPage,
        focusAtStart: String?,
        currentFocus: String?,
        homeAtStart: String,
        currentHome: String
    ) -> PhoneConversationCache.Entry? {
        guard focusAtStart == currentFocus,
              homeAtStart == currentHome,
              readFor == currentFocus,
              homeKey == currentHome else {
            return nil
        }
        rounds = PhoneConversation.merged(rounds, page.rounds)
        more = page.more
        return cacheEntry()
    }

    private func cacheEntry() -> PhoneConversationCache.Entry {
        PhoneConversationCache.Entry(rounds: rounds, more: more, read: read, partial: partial, readAt: readAt)
    }
}

/// Formats localized conversation match counts using exact string-catalog keys.
public enum PhoneConversationMatchFormat {
    public static func format(matched: Int, loaded: Int, lookup: (String) -> String) -> String {
        let matchedPart = matched == 1
            ? lookup("conversationMatchRound")
            : String.localizedStringWithFormat(lookup("conversationMatchRounds"), Int64(matched))
        let loadedPart = loaded == 1
            ? lookup("conversationLoadedRound")
            : String.localizedStringWithFormat(lookup("conversationLoadedRounds"), Int64(loaded))
        return String.localizedStringWithFormat(lookup("conversationMatchCount"), matchedPart, loadedPart)
    }
}
