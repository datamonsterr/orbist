import XCTest

/// The cards-edges part (scripts/phone-test-plan.ts): its test and the steps only it takes.
extension PhoneJourney {
    /// The captain: "why the phone renders the other cards edges short? that's a bug". While Home's row is still, the
    /// plain edges beside the shown card stand at its height (docs/ios.md, "Cards on the phone"), after a chevron turns
    /// the page, a swipe and a pick from the count's menu. Data: the sample's three cards, two of them with choices and the
    /// last without, so they draw at different heights. The disposable test home stays unjoined.
    func testCardRowEdges() async throws {
        app.launchEnvironment["INFINITARY_TEST_CARD_ROW_PROBE"] = "1"
        try await launchFresh()
        let open = app.buttons["open-sample"]
        XCTAssertTrue(open.waitForPresence(timeout: 10), app.debugDescription)
        tapOnPhone(open)
        let photo = "Pick the photo for the garden club’s home page"
        let friday = "Send the newsletter on Fridays?"
        let swap = "The events page lists the spring plant swap"
        verifyEdges(on: photo, after: "the sample opened")

        // The chevron makes a side card built for the glide the shown one, its own height unchanged.
        tapOnPhone(app.buttons["next-card"])
        verifyEdges(on: friday, after: "the chevron")
        tapOnPhone(app.buttons["next-card"])
        verifyEdges(on: swap, after: "the chevron")
        swipeRowLeft(from: cardHeading(swap))
        verifyEdges(on: photo, after: "a swipe")

        // A pick from the menu builds the card anew; the photo card's choices move from its foot into its scroller.
        showCard(swap)
        verifyEdges(on: swap, after: "a pick from the menu")
        showCard(photo)
        verifyEdges(on: photo, after: "a pick from the menu")
    }

    /// The row has come to rest on `title`, the bodies beside it have drawn, and the edges stand at the shown card's drawn
    /// height, within a point of rounding.
    private func verifyEdges(on title: String, after move: String) {
        let titles = app.staticTexts.matching(identifier: "card-title")
        let probe = app.descendants(matching: .any).matching(identifier: "card-row-probe").firstMatch
        let rested = NSPredicate { _, _ in
            titles.count == 1 && titles.firstMatch.label == title && probe.exists && probe.label.hasPrefix("beside drawn")
        }
        XCTAssertEqual(waitForPhonePredicate(rested, object: nil, timeout: 30), .completed,
                       "After \(move) the row never rested on \(title): \(titles.allElementsBoundByIndex.map(\.label)), \(probe.label)")
        let edges = app.descendants(matching: .any).matching(identifier: "card-row-edges").firstMatch
        let surfaces = app.descendants(matching: .any).matching(NSPredicate(format: "identifier IN %@", ["card-frame", "card-scroll"]))
        // The face's surface holds its scroller, so the tallest of them is the card as drawn.
        func card() -> CGFloat { surfaces.allElementsBoundByIndex.map(\.frame.height).max() ?? 0 }
        let matched = NSPredicate { _, _ in
            guard edges.exists, let height = Double(edges.label) else { return false }
            return abs(CGFloat(height) - card()) <= 1
        }
        let result = waitForPhonePredicate(matched, object: nil, timeout: 10)
        picture("card-row-edges-\(title.prefix(12))")
        XCTAssertEqual(result, .completed,
                       "After \(move) the edges beside \(title) stand \(edges.exists ? edges.label : "unread") points tall; the card is \(card())")
    }
}
