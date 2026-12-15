import Foundation
import Testing
@testable import InfinitaryKit

/// INF-7417, piece 1 of INF-7404's approved plan: the Home Screen widget's record, which slot it draws from, and where
/// its taps lead. The board is the one the desktop records for the project filter (PhoneProjectFocus.generated.json),
/// so the widget's counts are read against the counts that fixture's own test owns.
struct PhoneGlanceTests {
    private struct Fixture: Decodable {
        let board: PhoneBoard
        let pills: Pills
        let cards: [PhoneCard]
    }
    private struct Pills: Decodable { let waiting: Int; let working: Int }

    private func fixtureURL() throws -> URL {
        try #require(Bundle.module.url(forResource: "PhoneProjectFocus.generated", withExtension: "json", subdirectory: "Fixtures"))
    }

    private func fixture() throws -> Fixture {
        try JSONDecoder().decode(Fixture.self, from: Data(contentsOf: fixtureURL()))
    }

    private let mac = PhoneGlance.Computer(pin: "9f2c41d0", name: "Studio")

    private func card(_ json: String) throws -> PhoneCard {
        try JSONDecoder().decode(PhoneCard.self, from: Data(json.utf8))
    }

    private func glance(_ computer: PhoneGlance.Computer?, at: Double, waiting: Int = 1) -> PhoneGlance {
        PhoneGlance(computer: computer, at: at, waiting: waiting, working: 0, open: 1,
                    cards: [.init(id: "card-1", task: "t-1", key: "INF-1", title: "Answer the harbour master", ask: .note, project: "Infinitary")],
                    tasks: [], colors: nil)
    }

    // The plan's record: the counts match the app's (the Filter's totals), the cards are Home's stack in order, and the
    // working tasks are the ones those counts call working.
    @Test func theRecordHoldsWhatHomeShows() throws {
        let home = try fixture()
        let record = PhoneGlance.of(computer: mac, board: home.board, stack: home.cards, at: Date(timeIntervalSince1970: 1_793_984_400),
                                    colors: nil)
        #expect(record.computer == mac)
        #expect(record.at == 1_793_984_400)
        #expect(record.waiting == home.pills.waiting)
        #expect(record.working == home.pills.working)
        // Four tasks wait, but Home holds seven cards open: "+N more" counts the cards, not the tasks.
        #expect(record.open == 7)
        #expect(record.cards == [
            .init(id: "card-1", task: "t-1", key: "INF-1", title: "Answer the harbour master", ask: .note, project: "Infinitary"),
            .init(id: "card-5", task: "t-5", key: "HAR-5", title: "Relight the lamp", ask: .note, project: "Harbour"),
            .init(id: "card-fm", task: nil, key: nil, title: "First mate's note", ask: .note, project: nil),
            .init(id: "card-6", task: "t-6", key: "HAR-6", title: "Ring the bell", ask: .note, project: "Harbour"),
        ])
        // Every task here was last written at the same moment, so the board's order holds.
        #expect(record.tasks == [
            .init(id: "t-2", key: "INF-2", title: "Port the row's word"),
            .init(id: "t-4", key: "INF-4", title: "Sink the piles"),
            .init(id: "t-7", key: "WEB-7", title: "Compress the hero images"),
        ])
    }

    /// The fixture's board with each named task's fields replaced.
    private func fixture(changing changes: [String: [String: Any]]) throws -> Fixture {
        var json = try #require(JSONSerialization.jsonObject(with: Data(contentsOf: fixtureURL())) as? [String: Any])
        var board = try #require(json["board"] as? [String: Any])
        var tasks = try #require(board["tasks"] as? [[String: Any]])
        for i in tasks.indices { for (field, value) in changes[tasks[i]["id"] as? String ?? ""] ?? [:] { tasks[i][field] = value } }
        board["tasks"] = tasks; json["board"] = board
        return try JSONDecoder().decode(Fixture.self, from: JSONSerialization.data(withJSONObject: json))
    }

    // INF-7417's live proof: Home keeps a card that was answered or that its author ended until it is put aside, but the
    // widget names only cards that still wait, and counts only those under "+N more".
    @Test func anAnsweredOrEndedCardIsLeftOut() throws {
        let home = try fixture()
        let changes: [String: (String, PhoneJSON)] = [
            "card-1": ("ending", .object(["how": .string("chose"), "label": .string("Apply"), "actionId": .string("apply")])),
            "card-5": ("ended", .object(["line": .string("Its crewmate ended this card: done."), "at": .number(1_793_984_400_000)])),
        ]
        let stack = try home.cards.map { card -> PhoneCard in
            guard let (field, value) = changes[card.id] else { return card }
            guard case .object(var fields) = card.value else { throw CocoaError(.coderInvalidValue) }
            fields[field] = value
            return try PhoneCard(.object(fields))
        }
        let record = PhoneGlance.of(computer: mac, board: home.board, stack: stack, at: Date(timeIntervalSince1970: 1), colors: nil)
        #expect(record.cards.map(\.id) == ["card-fm", "card-6", "card-7", "card-8"])
        #expect(record.open == 5)
    }

    // The plan's working tasks are the most recently written first; the board's order breaks only a tie.
    @Test func theNewestWorkingTasksComeFirst() throws {
        let home = try fixture(changing: ["t-7": ["updatedAt": 1_793_984_400_000], "t-4": ["updatedAt": 1_793_984_390_000]])
        let record = PhoneGlance.of(computer: mac, board: home.board, stack: home.cards, at: Date(timeIntervalSince1970: 1), colors: nil)
        #expect(record.tasks.map(\.id) == ["t-7", "t-4", "t-2"])
    }

    // INF-9261, the captain's "Split by color: ember counts crew working now, cyan the rest": a crewmate waiting for its
    // checks (t-13) or with nothing continuing (t-3) is idle, so it never takes a working row or counts as working,
    // however recently it was written.
    @Test func anIdleCrewmateTakesNoWorkingRow() throws {
        let home = try fixture(changing: ["t-13": ["updatedAt": 1_793_984_400_000], "t-3": ["updatedAt": 1_793_984_390_000]])
        let record = PhoneGlance.of(computer: mac, board: home.board, stack: home.cards, at: Date(timeIntervalSince1970: 1), colors: nil)
        #expect(record.tasks.map(\.id) == ["t-2", "t-4", "t-7"])
        #expect(record.working == 6)
    }

    // INF-7418's review: a task resting at Working's end, waiting on others or put off by you, is not working in the
    // counts, so it never takes a working row, however recently it was written.
    @Test func aRestingTaskTakesNoWorkingRow() throws {
        let home = try fixture(changing: ["t-11": ["updatedAt": 1_793_984_400_000], "t-12": ["updatedAt": 1_793_984_390_000]])
        let record = PhoneGlance.of(computer: mac, board: home.board, stack: home.cards, at: Date(timeIntervalSince1970: 1), colors: nil)
        #expect(record.tasks.map(\.id) == ["t-2", "t-4", "t-7"])
        #expect(record.working == home.pills.working)
    }

    // The fixture waits on four tasks and works six now, so one task closed tells the waiting total from the working one.
    @Test func theCountsAreWaitingThenWorking() throws {
        let home = try fixture(changing: ["t-7": ["status": "done", "closedAt": 1_793_984_400_000]])
        let record = PhoneGlance.of(computer: mac, board: home.board, stack: home.cards, at: Date(timeIntervalSince1970: 1), colors: nil)
        #expect(record.waiting == 4)
        #expect(record.working == 5)
    }

    // INF-8452: the captain's answer "Show it under Working, marked first mate, Start off". A task handed to the first
    // mate is working though no crewmate holds it, so the widget and the Filter's pills count it as the Mac's glance does.
    @Test func aTaskHandedToTheFirstMateCountsAsWorking() throws {
        let home = try fixture(changing: ["t-9": ["status": "open", "closedReason": NSNull(), "closedAt": NSNull(), "startedAt": NSNull(),
                                                  "startPolicy": "on-request", "assignee": "firstmate", "firstmate": "handed",
                                                  "updatedAt": 1_793_984_400_000]])
        let record = PhoneGlance.of(computer: mac, board: home.board, stack: home.cards, at: Date(timeIntervalSince1970: 1), colors: nil)
        #expect(record.working == 7)
        #expect(record.tasks.first == .init(id: "t-9", key: "WS-9", title: "Tidy the workspace notes"))
        let pills = PhoneProjectFocus.pills(home.board)
        #expect(pills.working == 7)
        #expect(pills.projects.first { $0.id == "p-ws" }?.working == 1)
    }

    // The widget words what a card asks: a merge, a decision among buttons, or a note to read.
    @Test func aCardSaysWhatItAsks() throws {
        let merge = try card(#"{"id":"c-m","title":"Merge the pier","author":"crewmate","body":"<p>Ready.</p>","actions":[{"id":"merge","label":"Merge","effect":{"kind":"merge","after":"close"}}]}"#)
        let decision = try card(#"{"id":"c-d","title":"Pick a lamp","author":"crewmate","body":"<p>Which one?</p>","actions":[{"id":"red","label":"Red"},{"id":"green","label":"Green"}]}"#)
        let note = try card(#"{"id":"c-n","title":"Read it","author":"firstmate","body":"<p>Read it.</p>","actions":[]}"#)
        #expect(PhoneGlance.ask(merge) == .merge)
        #expect(PhoneGlance.ask(decision) == .decision)
        #expect(PhoneGlance.ask(note) == .note)
    }

    // The plan's limits: up to four cards and three working tasks.
    @Test func theRecordKeepsFourCardsAndThreeTasks() {
        let cards = (1...6).map { PhoneGlance.Card(id: "c-\($0)", task: nil, key: nil, title: "Card \($0)", ask: .note, project: nil) }
        let tasks = (1...5).map { PhoneGlance.Task(id: "t-\($0)", key: "INF-\($0)", title: "Task \($0)") }
        let record = PhoneGlance(computer: mac, at: 1, waiting: 6, working: 5, open: 6, cards: cards, tasks: tasks, colors: nil)
        #expect(record.cards.map(\.id) == ["c-1", "c-2", "c-3", "c-4"])
        #expect(record.tasks.map(\.id) == ["t-1", "t-2", "t-3"])
        #expect(record.waiting == 6)
        #expect(record.working == 5)
    }

    // The record's bytes in the Keychain: JSON of version 1, which a reader of another version draws as none.
    @Test func theRecordIsReadOnlyAtItsOwnVersion() throws {
        let record = glance(mac, at: 1_793_984_400)
        let bytes = try PhoneGlanceCoding.encode(record)
        let fields = try #require(JSONSerialization.jsonObject(with: bytes) as? [String: Any])
        #expect(Set(fields.keys) == ["v", "computer", "at", "waiting", "working", "open", "cards", "tasks"])
        #expect(fields["v"] as? Int == 1)
        #expect(PhoneGlanceCoding.decode(bytes) == record)
        let later = #"{"v":2,"at":1,"waiting":0,"working":0,"open":0,"cards":[],"tasks":[]}"#
        #expect(PhoneGlanceCoding.decode(Data(later.utf8)) == nil)
        #expect(PhoneGlanceCoding.decode(Data("not a record".utf8)) == nil)
    }

    // The plan's two slots: the app's names the computer shown; a push record counts only for that computer and only when
    // newer, and it never changes the theme.
    @Test func theWidgetDrawsTheNewerSlotForTheComputerShown() {
        let shade = PhoneGlance.Colors.shipped
        var app = glance(mac, at: 100); app.colors = shade
        let newer = glance(mac, at: 200, waiting: 3)
        let older = glance(mac, at: 50, waiting: 3)
        let elsewhere = glance(.init(pin: "41aa07e3", name: "Laptop"), at: 300, waiting: 3)

        #expect(PhoneGlance.shown(app: nil, push: newer) == nil)
        #expect(PhoneGlance.shown(app: app, push: nil) == app)
        let drawn = PhoneGlance.shown(app: app, push: newer)
        #expect(drawn?.waiting == 3)
        #expect(drawn?.at == 200)
        #expect(drawn?.colors == shade)
        #expect(PhoneGlance.shown(app: app, push: older) == app)
        #expect(PhoneGlance.shown(app: app, push: elsewhere) == app)
        // Once the phone left its computer, a push kept for it draws nothing.
        let left = PhoneGlance.none(at: 400, colors: nil)
        #expect(PhoneGlance.shown(app: left, push: glance(mac, at: 500))?.computer == nil)
    }

    /// INF-7419: a push writes the push slot only for the computer the app shows, since the widget follows it, and only
    /// with facts newer than the slot holds of that computer, since Apple may deliver an older push after a newer one;
    /// times are compared only within one computer's clock, and a slot the Keychain cannot read now is left unwritten.
    @Test func thePushSlotKeepsOnlyNewerFactsOfTheComputerShown() throws {
        let other = PhoneGlance.Computer(pin: "4b7e02a9", name: "Office")
        var shown: PhoneGlance? = glance(mac, at: 100)
        var slot: PhoneGlance? = glance(mac, at: 200)
        func keep(_ pushed: PhoneGlance) throws -> Bool {
            try PhoneGlanceStore.keepPushed(pushed, shown: { shown }, kept: { slot }, save: { slot = $0 })
        }
        #expect(try !keep(glance(mac, at: 150, waiting: 9)))
        #expect(try !keep(glance(mac, at: 200, waiting: 9)))
        #expect(slot == glance(mac, at: 200))
        // Another computer's push, however new, leaves the shown computer's facts in place.
        #expect(try !keep(glance(other, at: 900)))
        #expect(slot == glance(mac, at: 200))
        #expect(try keep(glance(mac, at: 260, waiting: 2)))
        #expect(slot == glance(mac, at: 260, waiting: 2))
        // Once the app shows the other computer, its pushes replace a record of the first, whatever that one's clock read.
        shown = glance(other, at: 50)
        #expect(try keep(glance(other, at: 70)))
        #expect(slot == glance(other, at: 70))
        // No computer shown, or none named by the push: nothing is written.
        shown = .none(at: 80, colors: nil)
        #expect(try !keep(glance(other, at: 990)))
        shown = glance(mac, at: 1)
        #expect(try !keep(glance(nil, at: 990)))
        slot = nil
        #expect(try keep(glance(mac, at: 1)))
        #expect(slot == glance(mac, at: 1))
        struct Locked: Error {}
        #expect(throws: Locked.self) {
            try PhoneGlanceStore.keepPushed(glance(mac, at: 900), shown: { shown }, kept: { throw Locked() }, save: { slot = $0 })
        }
        #expect(throws: Locked.self) {
            try PhoneGlanceStore.keepPushed(glance(mac, at: 900), shown: { throw Locked() }, kept: { slot }, save: { slot = $0 })
        }
        #expect(slot == glance(mac, at: 1))
    }

    /// INF-7419 and the plan's "clears the record when a computer is left or forgotten and at first launch": showing no
    /// computer empties the push slot as well, so a let-go computer's titles leave the Keychain, even when the push slot
    /// cannot be emptied now.
    @Test func showingNoComputerEmptiesThePushSlot() throws {
        var app: PhoneGlance? = glance(mac, at: 100)
        var pushed: PhoneGlance? = glance(mac, at: 200)
        let none = PhoneGlance.none(at: 300, colors: nil)
        try PhoneGlanceStore.showNone(none, saveApp: { app = $0 }, forgetPushed: { pushed = nil })
        #expect(app == none)
        #expect(pushed == nil)
        struct Locked: Error {}
        app = glance(mac, at: 100)
        try PhoneGlanceStore.showNone(none, saveApp: { app = $0 }, forgetPushed: { throw Locked() })
        #expect(app == none)
    }

    /// INF-7419 and the plan's "clears the record when a computer is left or forgotten": forgetting a computer the app
    /// does not show shows no computer while the app record still names it, as before the next computer's board is
    /// read, and otherwise empties the push slot only when it names that computer.
    @Test func forgettingAComputerNotShownLetsGoOfItsRecords() throws {
        let other = PhoneGlance.Computer(pin: "4b7e02a9", name: "Office")
        var app: PhoneGlance? = glance(mac, at: 100)
        var pushed: PhoneGlance? = glance(other, at: 200)
        var shownNone = 0
        func forget(_ pin: String) throws {
            try PhoneGlanceStore.forgot(pin, shown: { app }, kept: { pushed }, showNone: { shownNone += 1; app = nil; pushed = nil },
                                        forgetPushed: { pushed = nil })
        }
        // The app shows one computer and the push slot names the other: forgetting the other empties only the push slot.
        try forget(other.pin)
        #expect(app == glance(mac, at: 100))
        #expect(pushed == nil)
        #expect(shownNone == 0)
        // A push slot naming the computer shown stays when a third computer is forgotten.
        pushed = glance(mac, at: 200)
        try forget("e1c9a7f3")
        #expect(pushed == glance(mac, at: 200))
        #expect(shownNone == 0)
        // The app record still names the forgotten computer: no computer shows.
        try forget(mac.pin)
        #expect(shownNone == 1)
        #expect(app == nil && pushed == nil)
    }

    // The plan's links carry ids only and open the card, the task, Home ready to type, or Home.
    @Test func theLinksCarryIdsOnly() {
        #expect(PhoneGlanceLink.card(id: "card-1", computer: "9f2c41d0").url.absoluteString == "orbist://open/card/card-1?computer=9f2c41d0")
        #expect(PhoneGlanceLink.task(id: "t-2", computer: "9f2c41d0").url.absoluteString == "orbist://open/task/t-2?computer=9f2c41d0")
        #expect(PhoneGlanceLink.message.url.absoluteString == "orbist://open/message")
        #expect(PhoneGlanceLink.home.url.absoluteString == "orbist://open/home")
        for link: PhoneGlanceLink in [.card(id: "a/b?c d", computer: "9f2c41d0"), .task(id: "t-2", computer: "9f2c41d0"), .message, .home] {
            #expect(PhoneGlanceLink(link.url) == link, "\(link.url)")
        }
    }

    @Test func otherLinksAreNotTheWidgets() throws {
        for text in ["orbist://join?pin=9f2c41d0", "orbist://open/card/card-1", "orbist://open/card?computer=9f2c41d0",
                     "orbist://open/card/a/b?computer=9f2c41d0", "orbist://open/settings", "https://open/home",
                     "orbist://elsewhere/home"] {
            #expect(PhoneGlanceLink(try #require(URL(string: text))) == nil, "\(text)")
        }
    }
}
