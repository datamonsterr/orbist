import XCTest

/// The sample part (scripts/phone-test-plan.ts): its test and the steps only it takes.
extension PhoneJourney {
    /// The first screen's sample (docs/ios.md, "The sample"): made-up cards, tasks and Activity drawn by the app's own
    /// views, with no computer joined. Data: the sample's own English words. Completion: an answered card leaves and its
    /// task is done, a started task's Crewmate tab reads, a message gets the sample's fixed reply, Settings links the
    /// privacy policy and asks for no notifications, and leaving from the line under the bar or from Your computer
    /// returns to the first screen. On an iPad, the one with a keyboard's focus, the sample opens and leaves by keys
    /// (docs/keyboard.md, "A new feature"). The disposable test home stays unjoined.
    func testSample() async throws {
        try await launchFresh()
        // The first screen says the app needs Orbist on a computer, and links where to get it.
        XCTAssertTrue(app.staticTexts["This app works with Orbist on your computer."].exists, app.debugDescription)
        XCTAssertTrue(app.links["get-orbist"].exists, app.debugDescription)
        let scan = app.buttons["scan-code"]
        XCTAssertTrue(scan.isHittable, app.debugDescription)
        XCTAssertFalse(scan.label.isEmpty)
        XCTAssertGreaterThanOrEqual(scan.frame.height, 44)
        XCTAssertTrue(app.staticTexts["Scan the QR code once, then confirm your computer."].exists)
        let open = app.buttons["open-sample"]
        XCTAssertLessThan(scan.frame.minY, open.frame.minY)
        XCTAssertTrue(open.waitForPresence(timeout: 10), app.debugDescription)
        picture("sample-first-screen")

        let pad = UIDevice.current.userInterfaceIdiom == .pad
        if pad {
            // As PhoneKeys owns, each unmodified key is one actual input. Only the last has a visible result: the sample
            // opens once Return reaches the row, whichever of Tab and Down put the ring there. Xcode emits the physical
            // Return for LF.
            app.typeKey("\t", modifierFlags: [])
            app.typeKey(XCUIKeyboardKey.downArrow.rawValue, modifierFlags: [])
            app.typeKey("\n", modifierFlags: [])
        } else {
            tapOnPhone(open)
        }
        let photo = cardHeading("Pick the photo for the garden club’s home page")
        XCTAssertTrue(photo.waitForPresence(timeout: 10), app.debugDescription)
        XCTAssertTrue(app.staticTexts["This is a sample with made-up work."].exists, "The line under the bar says it is a sample")
        let choose = app.buttons["card-action-sunflowers"]
        XCTAssertTrue(choose.waitForPresence(timeout: 10), app.debugDescription)
        waitUntilEnabled(choose)
        picture("sample-home")

        // A message gets the sample's one fixed reply, and stays on this phone; sending closes the keyboard (MessageComposer).
        let input = app.textFields["message-box"]
        focusForPhoneTyping(input, in: app); input.typeText("When is the plant swap?")
        tapOnPhone(app.buttons["send-message"])
        let reply = app.descendants(matching: .any).matching(identifier: "last-turn-reply").firstMatch
        XCTAssertTrue(reply.waitForPresence(timeout: 10), app.debugDescription)
        XCTAssertTrue(reply.label.contains("This is a sample, so your message stayed on this phone."), reply.label)
        XCTAssertTrue(app.keyboards.firstMatch.waitForAbsence(timeout: 10), "Sending closes the keyboard")
        picture("sample-reply")
        tapOnPhone(reply)
        let conversation = app.descendants(matching: .any).matching(identifier: "conversation-round-0").firstMatch
        XCTAssertTrue(conversation.waitForPresence(timeout: 10), app.debugDescription)
        XCTAssertFalse(app.staticTexts["conversation-partial"].exists)
        tapOnPhone(app.buttons["close-conversation"])

        // Answering a card takes it off the stack, and its task moves to Done.
        tapOnPhone(choose)
        XCTAssertTrue(photo.waitForAbsence(timeout: 10), "The answered card left the stack")
        tab("Tasks")
        let newsletter = app.buttons["task-sample-3"]
        XCTAssertTrue(newsletter.waitForPresence(timeout: 10), app.debugDescription)
        XCTAssertTrue(newsletter.label.contains("Write the spring newsletter"), newsletter.label)
        XCTAssertFalse(app.buttons["group-waiting"].exists, "Nothing waits on you once the photo card is answered")
        picture("sample-tasks")
        // A started task's record reads its Crewmate tab with no fault line.
        tapOnPhone(newsletter)
        let crewmateTab = app.buttons["record-tab-crewmate"]
        XCTAssertTrue(crewmateTab.waitForPresence(timeout: 10), app.debugDescription); tapOnPhone(crewmateTab)
        XCTAssertEqual(waitForPhonePredicate(NSPredicate(format: "selected == true"), object: crewmateTab, timeout: 10), .completed)
        XCTAssertTrue(app.staticTexts["No session lines to show yet."].waitForPresence(timeout: 10), app.debugDescription)
        XCTAssertFalse(app.staticTexts["This crewmate's session could not be read."].exists, app.debugDescription)
        picture("sample-crewmate")
        tapOnPhone(app.buttons["close-record"])
        tab("Activity")
        XCTAssertTrue(app.staticTexts.matching(NSPredicate(format: "identifier == 'activity-text' AND label CONTAINS %@",
            "Started writing the spring newsletter")).firstMatch.waitForPresence(timeout: 10), app.debugDescription)
        picture("sample-activity")

        // Settings opens from the keyboard; General links the privacy policy, and Your computer leaves the sample.
        try await pressPhoneKey(",", modifiers: .command, in: app)
        let general = app.buttons["phone-settings-general"]
        XCTAssertTrue(general.waitForPresence(timeout: 10), app.debugDescription)
        XCTAssertFalse(app.buttons["phone-settings-integrations"].exists, "The sample shows only this phone's own pages")
        tapOnPhone(general)
        XCTAssertTrue(app.links["privacy-policy"].waitForPresence(timeout: 10), app.debugDescription)
        // INF-7401's approved plan, piece 6: General links the live downloads listing in the phone's words.
        let downloads = app.links["downloads"]
        XCTAssertTrue(downloads.waitForPresence(timeout: 10), app.debugDescription)
        XCTAssertEqual(downloads.label, "Get Orbist for your computer")
        picture("sample-settings-general")
        // The approved plan: every control works from the keyboard. With no update offered, Return on General opens the
        // privacy policy in the browser, with nothing focused first. That visits the public policy page, which only an
        // approved proof run may do, so it runs only when the run asks for the visit (phone.yml's
        // site_visit input); an ordinary run stays off the site. Safari's address field in the active tab shows the
        // site, then, once pressed, the whole address, and the page's heading shows it loaded the policy.
        if pad && ProcessInfo.processInfo.environment["INFINITARY_PHONE_SITE_VISIT"] == "1" {
            let policyPage = "https://github.com/datamonsterr/orbist/blob/main/docs/mobile.md#privacy"
            app.typeKey("\n", modifierFlags: [])
            let safari = XCUIApplication(bundleIdentifier: "com.apple.mobilesafari")
            XCTAssertTrue(safari.wait(for: .runningForeground, timeout: 20), "Return on General opens the privacy policy")
            // The active tab's own address field is a button until pressed and a text field holding the whole address after;
            // pressing it also opens a second field labeled Address over the page, which shows only the site, beside
            // Safari's first-use search prompt on a fresh simulator.
            let activeTab = NSPredicate(format: "identifier BEGINSWITH 'SearchFieldItemView?isActive=true'")
            let address = safari.buttons.matching(activeTab).firstMatch
            let editor = safari.textFields.matching(activeTab).firstMatch
            XCTAssertTrue(address.waitForPresence(timeout: 20), "Safari shows the tab's address field: \(safari.debugDescription)")
            XCTAssertTrue(waitForPhonePredicate(NSPredicate(format: "value CONTAINS 'github.com'"), object: address,
                                                timeout: 20) == .completed, "The address field shows Orbist's site: \(safari.debugDescription)")
            let heading = safari.webViews.firstMatch.otherElements
                .matching(NSPredicate(format: "label == 'Privacy'")).firstMatch
            XCTAssertTrue(heading.waitForPresence(timeout: 30), "The page's heading is the privacy policy: \(safari.debugDescription)")
            XCTAssertFalse(safari.webViews.firstMatch.staticTexts["Page not found"].exists, safari.debugDescription)
            tapOnPhone(address)
            let firstUse = safari.scrollViews["UniversalSearchFirstTimeExperienceView"].buttons["Continue"]
            if firstUse.waitForPresence(timeout: 3) {
                tapOnPhone(firstUse)
                // Reading a missing element's value fails the test, so the editor's existence is asked first.
                if !editor.exists { tapOnPhone(address) } else if editor.value as? String != policyPage { tapOnPhone(editor) }
            }
            XCTAssertTrue(editor.waitForPresence(timeout: 10), "Pressing the address field edits it: \(safari.debugDescription)")
            // Safari swaps the site for the whole address a moment after the press, so the value is waited for.
            XCTAssertTrue(waitForPhonePredicate(NSPredicate(format: "value == %@", policyPage), object: editor, timeout: 10) == .completed,
                          "The address field shows \(policyPage): \(safari.debugDescription)")
            app.activate()
            XCTAssertTrue(app.links["privacy-policy"].waitForPresence(timeout: 10), app.debugDescription)
        }
        // Every control works from the keyboard: the first Tab rings the privacy policy and the second the downloads
        // link. This follows the policy visit, whose Return must find nothing ringed.
        if pad {
            app.typeKey("\t", modifierFlags: [])
            XCTAssertTrue(app.links["privacy-policy"].isSelected, "Tab rings the privacy policy: \(app.debugDescription)")
            app.typeKey("\t", modifierFlags: [])
            XCTAssertTrue(downloads.isSelected, "Tab rings the downloads link: \(app.debugDescription)")
            XCTAssertFalse(app.links["privacy-policy"].isSelected, "One link is ringed at a time")
        }
        tapOnPhone(app.buttons["phone-settings-back"])
        let devices = app.buttons["phone-settings-devices"]
        XCTAssertTrue(devices.waitForPresence(timeout: 10), app.debugDescription); tapOnPhone(devices)
        XCTAssertTrue(app.staticTexts[pad ? "This iPad" : "This phone"]
            .waitForPresence(timeout: 10), app.debugDescription)
        XCTAssertFalse(app.otherElements["push-section"].exists, "The sample asks for no notifications: \(app.debugDescription)")
        closeComputerDetails()
        try await pressPhoneKey("i", modifiers: .command, in: app)
        XCTAssertTrue(app.staticTexts["home-name"].waitForPresence(timeout: 10), app.debugDescription)
        XCTAssertEqual(app.staticTexts["home-name"].label, "Sample computer")
        XCTAssertFalse(app.buttons["add-computer"].exists, "The sample's page adds no computer")
        let leave = app.buttons.matching(identifier: "leave-sample").firstMatch
        // On an iPad keyboard Return leaves from the page as it opens, with nothing focused first.
        if pad { app.typeKey("\n", modifierFlags: []) } else { tapOnPhone(leave) }
        XCTAssertTrue(app.buttons["paste-link"].waitForPresence(timeout: 10), "Leaving returns to the first screen")

        // The line under the bar leaves too, and a sample opened again starts over.
        tapOnPhone(app.buttons["open-sample"])
        XCTAssertTrue(photo.waitForPresence(timeout: 10), "The sample starts over: \(app.debugDescription)")
        tapOnPhone(app.buttons.matching(identifier: "leave-sample").firstMatch)
        XCTAssertTrue(app.buttons["paste-link"].waitForPresence(timeout: 10), "Leaving returns to the first screen")
        let state = try await home("state", method: "GET")
        XCTAssertEqual((state["devices"] as? [Any])?.count, 0, "The sample joined nothing")
    }
}
