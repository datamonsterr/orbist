import Foundation
import Testing
@testable import InfinitaryKit

@Suite("PhoneFirstRun")
struct PhoneFirstRunTests {
    @Test("decodes stage greeting state and evaluates visibility invariant across all combinations")
    func stageGreetingInvariant() throws {
        let json = #"{"gateOpen":false,"greetingState":"stage","firstTurnAt":null,"welcomedAt":1000}"#
        let decoded = try JSONDecoder().decode(PhoneFirstRun.self, from: Data(json.utf8))
        #expect(decoded.showsStageGreeting)

        let cases: [(gateOpen: Bool, greetingState: String?, firstTurnAt: Double?, expected: Bool)] = [
            (false, "stage", nil, true),
            (false, "stage", 1234, false),
            (false, nil, nil, false),
            (false, nil, 1234, false),
            (false, "other", nil, false),
            (false, "other", 1234, false),
            (true, "stage", nil, false),
            (true, "stage", 1234, false),
            (true, nil, nil, false),
            (true, nil, 1234, false),
            (true, "other", nil, false),
            (true, "other", 1234, false),
        ]
        for entry in cases {
            let record = PhoneFirstRun(
                gateOpen: entry.gateOpen,
                greetingState: entry.greetingState,
                firstTurnAt: entry.firstTurnAt
            )
            #expect(record.showsStageGreeting == entry.expected)
        }
        #expect(cases.count == 12)
    }
}
