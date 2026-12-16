import XCTest

/// Conversation and project scope in the sample (design/gpui-redesign/design.md, "Home and scope" and "Conversation";
/// docs/mobile-plan.md step C). Self-contained: its own launch of the sample, no PHONE_TEST_HOME and no journey
/// harness, so it runs on a fresh simulator with a hardware keyboard. Data: the sample's own English words, its Garden
/// club project (`p-sample`) and its Observatory project (`p-observatory`). Completion: Conversation opens before the
/// first send and opens a waiting question on Home; a search finds one loaded round, says when nothing matches and
/// clears; and each project keeps its own unsent draft.
///
/// Run: xcodebuild -project ios/Infinitary/Infinitary.xcodeproj -scheme Infinitary -configuration Debug
///   -xcconfig ios/Infinitary/SimulatorTests.xcconfig -destination "platform=iOS Simulator,id=$SIMULATOR_UDID"
///   -only-testing:InfinitaryUITests/ConversationSampleTests test
@MainActor final class ConversationSampleTests: XCTestCase {
    private let app = XCUIApplication()
    private let photoTitle = "Pick the photo for the garden club’s home page"
    private let wait: TimeInterval = 15

    /// Every test launches its own fresh sample.
    private func launchSample() {
        continueAfterFailure = false
        app.launchEnvironment["INFINITARY_ISOLATED_PHONE_TEST"] = "1"
        app.launchArguments += ["-AppleLanguages", "(en)", "-AppleLocale", "en_US"]
        XCUIDevice.shared.orientation = .portrait
        app.launch()
        let open = app.buttons["open-sample"]
        XCTAssertTrue(open.waitForExistence(timeout: wait), "The first screen offers the sample")
        open.tap()
        XCTAssertTrue(app.buttons["card-action-sunflowers"].waitForExistence(timeout: wait), "The sample's photo question")
    }

    func testConversationOpensBeforeFirstSendAndLeadsToTheWaitingQuestion() {
        launchSample()
        XCTAssertFalse(element("last-turn-reply").exists, "Nothing was sent yet")
        tap(app.buttons["open-conversation"])
        XCTAssertTrue(element("conversation-show").waitForExistence(timeout: wait), "Conversation opens before the first send")

        app.segmentedControls["conversation-show"].buttons["Cards"].firstMatch.tap()
        let waiting = element("conversation-section-waiting")
        XCTAssertTrue(waiting.waitForExistence(timeout: wait), "Waiting on you")
        let question = waiting.descendants(matching: .any)
            .matching(NSPredicate(format: "label CONTAINS %@", photoTitle)).firstMatch
        XCTAssertTrue(question.waitForExistence(timeout: wait), "The photo question waits on you")
        tap(question)

        XCTAssertTrue(waitGone(element("conversation-show")), "Conversation closes on the pick")
        XCTAssertTrue(app.buttons["card-action-sunflowers"].waitForExistence(timeout: wait), "The question on Home")
        XCTAssertTrue(app.buttons["card-action-sunflowers"].isHittable, "Its answer can be pressed")
    }

    func testSearchFindsALoadedRoundSaysNoMatchesAndClears() {
        launchSample()
        send("When is the plant swap?")
        send("Which seeds do we order?")
        tap(app.buttons["open-conversation"])
        XCTAssertTrue(said("When is the plant swap?").waitForExistence(timeout: wait), app.debugDescription)
        XCTAssertTrue(said("Which seeds do we order?").exists)

        let search = element("conversation-search")
        XCTAssertTrue(search.waitForExistence(timeout: wait), "Everything offers a search")
        search.tap()
        search.typeText("swap")
        XCTAssertTrue(waitGone(said("Which seeds do we order?")), "Only the matching round stays")
        XCTAssertTrue(said("When is the plant swap?").exists)
        let count = app.staticTexts.matching(NSPredicate(format: "label BEGINSWITH %@", "1 matching round in")).firstMatch
        XCTAssertTrue(count.waitForExistence(timeout: wait), "The count names one matching round of the loaded rounds")
        XCTAssertFalse(element("conversation-no-matches").exists)

        tap(app.buttons["conversation-clear-search"])
        XCTAssertTrue(said("Which seeds do we order?").waitForExistence(timeout: wait), "Clear shows every loaded round")
        search.tap()
        search.typeText("zzqx")
        XCTAssertTrue(element("conversation-no-matches").waitForExistence(timeout: wait), "No matches is said")
        XCTAssertFalse(said("When is the plant swap?").exists, "No round shows for words nobody wrote")

        tap(app.buttons["conversation-clear-search"])
        XCTAssertTrue(said("When is the plant swap?").waitForExistence(timeout: wait))
        XCTAssertTrue(said("Which seeds do we order?").exists)
        XCTAssertFalse(element("conversation-no-matches").exists)
        XCTAssertTrue(holds(search, nil), "Clear empties the search")
    }

    func testEachProjectKeepsItsOwnDraft() {
        launchSample()
        let box = app.textFields["message-box"]
        choose("p-sample")
        type("garden draft", into: box)
        choose("p-observatory")
        XCTAssertTrue(holds(box, nil), "Observatory starts with its own empty draft")
        type("sky draft", into: box)
        choose("p-sample")
        XCTAssertTrue(holds(box, "garden draft"), "Garden club's draft comes back")
        choose("all-projects")
        XCTAssertTrue(holds(box, nil), "All projects keeps its own empty draft")
        choose("p-observatory")
        XCTAssertTrue(holds(box, "sky draft"), "Observatory's draft comes back")
    }

    // MARK: steps

    private func element(_ identifier: String) -> XCUIElement {
        app.descendants(matching: .any).matching(identifier: identifier).firstMatch
    }

    private func said(_ words: String) -> XCUIElement {
        element("conversation-scroll").descendants(matching: .any)
            .matching(NSPredicate(format: "label CONTAINS %@", words)).firstMatch
    }

    private func tap(_ target: XCUIElement) {
        XCTAssertTrue(target.waitForExistence(timeout: wait), "\(target) is missing\n\(app.debugDescription)")
        XCTAssertTrue(waitFor(NSPredicate(format: "hittable == true"), target), "\(target) cannot be pressed")
        target.tap()
    }

    private func type(_ words: String, into box: XCUIElement) {
        tap(box)
        box.typeText(words)
        XCTAssertTrue(holds(box, words), "The message box holds \(words)")
    }

    private func send(_ words: String) {
        type(words, into: app.textFields["message-box"])
        tap(app.buttons["send-message"])
        let reply = element("last-turn-reply")
        XCTAssertTrue(waitFor(NSPredicate(format: "label CONTAINS %@", "This is a sample, so your message stayed on this phone."), reply))
        XCTAssertTrue(holds(app.textFields["message-box"], nil), "Sending empties the message box")
    }

    /// Picks a project, or all projects, in the Filter sheet, which closes on the pick.
    private func choose(_ id: String) {
        tap(app.buttons["project-filter"])
        let row = app.buttons["project-filter-\(id)"]
        tap(row)
        XCTAssertTrue(waitGone(row), "A pick closes the sheet")
    }

    /// The field holds exactly `words`, or with nil is empty: an empty field reports nothing or its placeholder as value.
    private func holds(_ field: XCUIElement, _ words: String?) -> Bool {
        XCTAssertTrue(field.waitForExistence(timeout: wait), "\(field) is missing")
        if let words { return waitFor(NSPredicate(format: "value == %@", words), field) }
        let placeholder = field.placeholderValue ?? ""
        return waitFor(NSPredicate(format: "value == nil OR value == '' OR value == %@", placeholder), field)
    }

    private func waitGone(_ target: XCUIElement) -> Bool { waitFor(NSPredicate(format: "exists == false"), target) }

    private func waitFor(_ predicate: NSPredicate, _ target: XCUIElement) -> Bool {
        XCTWaiter().wait(for: [XCTNSPredicateExpectation(predicate: predicate, object: target)], timeout: wait) == .completed
    }
}
