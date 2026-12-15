import Foundation
import Testing
@testable import InfinitaryKit

/// INF-7418, piece 2 of INF-7404's approved plan: what Check what's waiting says, read from the widget's record of the
/// board the desktop records for the project filter (PhoneProjectFocus.generated.json), and what Message your first mate
/// says for each way a send ends. The record's own counts and rows are `PhoneGlanceTests`'s.
struct PhoneShortcutTests {
    private struct Fixture: Decodable {
        let board: PhoneBoard
        let pills: Pills
        let cards: [PhoneCard]
    }
    private struct Pills: Decodable { let waiting: Int; let working: Int }

    private func fixture() throws -> Fixture {
        let url = try #require(Bundle.module.url(forResource: "PhoneProjectFocus.generated", withExtension: "json", subdirectory: "Fixtures"))
        return try JSONDecoder().decode(Fixture.self, from: Data(contentsOf: url))
    }

    private func record(at: Date) throws -> PhoneGlance {
        let home = try fixture()
        return PhoneGlance.of(computer: .init(pin: "9f2c41d0", name: "Studio"), board: home.board, stack: home.cards, at: at, colors: nil)
    }

    // The plan: "says the counts and titles". The counts are the Filter's totals the fixture records; seven cards are
    // open, so the four titles the record keeps are named and the three cards beyond them are counted. The list's
    // joining words are the locale's, which `PhoneFormats.list` owns.
    @Test func aLiveCheckSaysTheCountsAndTheTitles() throws {
        let now = Date(timeIntervalSince1970: 1_793_984_400)
        let pills = try fixture().pills
        let said = PhoneShortcut.said(try record(at: now), live: true, now: now)
        let cards = PhoneFormats.list(["Answer the harbour master", "Relight the lamp", "First mate's note", "Ring the bell", "3 more cards"])
        #expect(said == "\(pills.waiting) tasks wait on you on Studio. Waiting: \(cards). \(pills.working) tasks are working.")
    }

    // The plan: "otherwise answering from the record with its time". The record was written at 9:00 the same day, so
    // the time alone is said, as this machine's locale writes a short time.
    @Test func aCheckFromTheRecordSaysWhenItsFactsWereTrue() throws {
        var calendar = Calendar(identifier: .gregorian)
        calendar.timeZone = .current
        let written = try #require(calendar.date(from: DateComponents(year: 2026, month: 11, day: 29, hour: 9, minute: 0)))
        let now = written.addingTimeInterval(40 * 60)
        let said = PhoneShortcut.said(try record(at: written), live: false, now: now)
        let nine = written.formatted(Date.FormatStyle(date: .omitted, time: .shortened, locale: .current))
        #expect(said.hasPrefix("Studio is out of reach. As of \(nine): 4 tasks wait on you on Studio."))
    }

    // A phone that shows no computer says what the widget says.
    @Test func aCheckWithNoComputerSaysToJoin() {
        #expect(PhoneShortcut.said(nil, live: false) == "Open Orbist to join your computer")
        #expect(PhoneShortcut.said(.none(at: 0, colors: nil), live: true) == "Open Orbist to join your computer")
    }

    // The plan: "confirms only after the computer accepts, gives up at 15 seconds saying nothing was sent".
    @Test func eachEndOfASendSaysWhatHappened() {
        #expect(PhoneShortcut.said(.sent, computer: "Studio") == "Sent to Studio.")
        #expect(PhoneShortcut.said(.outOfReach, computer: "Studio") == "Studio is out of reach. Nothing was sent.")
        #expect(PhoneShortcut.said(.unconfirmed, computer: "Studio")
            == "Studio did not answer in time, so the message may not have arrived. Check it before sending again.")
    }
}
