import Testing
@testable import InfinitaryKit

struct LiveCardAlertTests {
    private func card(_ id: String, _ fields: [String: PhoneJSON] = [:]) -> PhoneCard {
        PhoneCard(trusted: .object(fields.merging(["id": .string(id)]) { _, new in new }))
    }

    @Test func learnsReadsReplayAndRepeatedSnapshots() {
        var arrivals = LiveCardArrivals()
        let initial = card("first")
        let replay = card("replay")
        #expect(arrivals.observe([initial], live: false).isEmpty)
        #expect(arrivals.observe([initial, replay], live: false).isEmpty)
        #expect(arrivals.observe([], live: true).isEmpty)
        let fresh = [card("a"), card("b")]
        #expect(arrivals.observe([initial, replay] + fresh, live: true).map(\.id) == ["a", "b"])
        #expect(arrivals.observe(fresh, live: true).isEmpty)
        #expect(arrivals.observe([card("a", ["lifecycleId": .string("next")])], live: true).map(\.id) == ["a"])
    }

    @Test func ignoresSeenWaitingEndedAndMinimizedCards() {
        var arrivals = LiveCardArrivals()
        let cards = [
            card("seen", ["currentUpdateSeen": .bool(true)]),
            card("waiting", ["awaiting": .string("answer")]),
            card("past", ["ending": .object([:])]),
            card("aside", ["minimized": .bool(true)])
        ]
        #expect(arrivals.observe(cards, live: true).isEmpty)
        #expect(arrivals.observe(cards.map { card($0.id) }, live: true).isEmpty)
    }
}
