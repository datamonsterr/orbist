import Foundation
import Testing
@testable import InfinitaryKit

struct PhoneConversationHistoryTests {
    private func makeRound(id: String, you: String, reply: String? = nil, at: Double = 1000) -> PhoneConversationRound {
        var dict: [String: Any] = ["id": id, "kind": "message", "at": at, "you": you]
        if let reply { dict["reply"] = ["text": reply] }
        let data = try! JSONSerialization.data(withJSONObject: dict)
        return try! JSONDecoder().decode(PhoneConversationRound.self, from: data)
    }

    @Test func searchCountsMatchesIgnoresCaseAndKeepsLoadEarlierAvailable() {
        var history = PhoneConversationHistory()
        history.activateScope(homeKey: "home-a", focus: "p-sample", cached: nil)
        let r1 = makeRound(id: "r1", you: "When is the plant swap?", reply: "Saturday morning.", at: 2000)
        let r2 = makeRound(id: "r2", you: "Which seeds do we order?", reply: "Sunflowers and basil.", at: 1000)
        _ = history.applyReadNewest(
            page: PhoneConversationPage(rounds: [r1, r2], more: true),
            turnBefore: nil,
            currentTurn: nil,
            focusAtStart: "p-sample",
            currentFocus: "p-sample",
            homeAtStart: "home-a",
            currentHome: "home-a"
        )

        history.searchQuery = "SWAP"
        let matched = history.filteredRounds(nil)
        #expect(matched.map(\.id) == ["r1"])
        #expect(history.canLoadEarlier)

        history.searchQuery = "zzqx"
        #expect(history.filteredRounds(nil).isEmpty)
        #expect(history.canLoadEarlier)

        history.searchQuery = "   "
        #expect(!history.isSearching)
        #expect(history.filteredRounds(nil).map(\.id) == ["r1", "r2"])
    }

    @Test func rejectsStaleAsyncResultsAndResetsSearchOnScopeOrHomeChange() {
        var history = PhoneConversationHistory()
        history.activateScope(homeKey: "home-a", focus: "p-sample", cached: nil)
        history.searchQuery = "swap"

        // Scope changes before readNewest completes.
        history.activateScope(homeKey: "home-a", focus: "p-observatory", cached: nil)
        #expect(history.searchQuery.isEmpty)

        let stale = makeRound(id: "stale", you: "Old sample round")
        let entry = history.applyReadNewest(
            page: PhoneConversationPage(rounds: [stale], more: false),
            turnBefore: nil,
            currentTurn: nil,
            focusAtStart: "p-sample",
            currentFocus: "p-observatory",
            homeAtStart: "home-a",
            currentHome: "home-a"
        )
        #expect(entry == nil)
        #expect(history.rounds.isEmpty)

        // Home changes before readEarlier completes.
        let obsRound = makeRound(id: "obs", you: "Observatory round")
        _ = history.applyReadNewest(
            page: PhoneConversationPage(rounds: [obsRound], more: true),
            turnBefore: nil,
            currentTurn: nil,
            focusAtStart: "p-observatory",
            currentFocus: "p-observatory",
            homeAtStart: "home-a",
            currentHome: "home-a"
        )
        history.activateScope(homeKey: "home-b", focus: "p-observatory", cached: nil)
        let earlierEntry = history.applyReadEarlier(
            page: PhoneConversationPage(rounds: [makeRound(id: "old", you: "Old")], more: false),
            focusAtStart: "p-observatory",
            currentFocus: "p-observatory",
            homeAtStart: "home-a",
            currentHome: "home-b"
        )
        #expect(earlierEntry == nil)
        #expect(history.rounds.isEmpty)
    }

    @Test func restoresCachedHistoryAndDisablesPagingOnPartial() {
        var history = PhoneConversationHistory()
        history.activateScope(homeKey: "home-a", focus: "p-sample", cached: nil)
        let cachedEntry = PhoneConversationCache.Entry(
            rounds: [makeRound(id: "c1", you: "Cached round")],
            more: true,
            read: true,
            partial: false,
            readAt: nil
        )
        history.activateScope(homeKey: "home-a", focus: "p-observatory", cached: cachedEntry)
        #expect(history.rounds.map(\.id) == ["c1"])
        #expect(history.canLoadEarlier)

        // Partial read on fresh scope disables paging.
        history.activateScope(homeKey: "home-b", focus: nil, cached: nil)
        let partialEntry = history.applyReadNewestFailure(
            partialError: true,
            focusAtStart: nil,
            currentFocus: nil,
            homeAtStart: "home-b",
            currentHome: "home-b"
        )
        #expect(partialEntry?.partial == true)
        #expect(history.partial)
        #expect(!history.canLoadEarlier)
    }

    @Test func formatsEnglishMatchCountForZeroOneTwoUsingExactXcstringsKeys() {
        let strings: [String: String] = [
            "conversationMatchRound": "1 matching round",
            "conversationMatchRounds": "%lld matching rounds",
            "conversationLoadedRound": "1 loaded round",
            "conversationLoadedRounds": "%lld loaded rounds",
            "conversationMatchCount": "%1$@ in %2$@",
        ]
        let lookup: (String) -> String = { key in strings[key] ?? "MISSING:\(key)" }

        #expect(PhoneConversationMatchFormat.format(matched: 0, loaded: 2, lookup: lookup) == "0 matching rounds in 2 loaded rounds")
        #expect(PhoneConversationMatchFormat.format(matched: 1, loaded: 2, lookup: lookup) == "1 matching round in 2 loaded rounds")
        #expect(PhoneConversationMatchFormat.format(matched: 2, loaded: 2, lookup: lookup) == "2 matching rounds in 2 loaded rounds")
        #expect(PhoneConversationMatchFormat.format(matched: 1, loaded: 1, lookup: lookup) == "1 matching round in 1 loaded round")
    }
}
