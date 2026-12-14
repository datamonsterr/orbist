import Foundation

/// The first-run record read from `inf:app:first-run` (INF-9573; docs/first-launch.md).
public struct PhoneFirstRun: Decodable, Equatable, Sendable {
    public let gateOpen: Bool
    public let greetingState: String?
    public let firstTurnAt: Double?

    public init(gateOpen: Bool, greetingState: String? = nil, firstTurnAt: Double? = nil) {
        self.gateOpen = gateOpen
        self.greetingState = greetingState
        self.firstTurnAt = firstTurnAt
    }

    public var showsStageGreeting: Bool {
        !gateOpen && greetingState == "stage" && firstTurnAt == nil
    }
}

public extension ReadOnlySession {
    var showsStageGreeting: Bool {
        guard let firstRun, firstRun.showsStageGreeting else { return false }
        return lastTurn == nil
    }
}
