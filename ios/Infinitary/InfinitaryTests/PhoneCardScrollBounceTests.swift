import SwiftUI
import XCTest
@testable import Infinitary

/// The card's scroller holds its bounce through a scroll's phases (PhoneCardPane.bouncesUntilRest).
@MainActor final class PhoneCardScrollBounceTests: XCTestCase {
    /// Each phase a scroll passes through, with whether the keyboard is up as it arrives, and the hold after each.
    private func holds(_ steps: [(ScrollPhase, Bool)]) -> [Bool] {
        var bouncing = false
        return steps.map { phase, keyboardUp in
            bouncing = PhoneCardPane.bouncesUntilRest(after: phase, keyboardUp: keyboardUp, bouncing: bouncing)
            return bouncing
        }
    }

    /// INF-2737: a flick on a card that fits above the keyboard closes the keyboard, and the card bounces on until that
    /// scroll settles, after the keyboard has gone.
    func testScrollThatClosesTheKeyboardBouncesUntilItRests() {
        XCTAssertEqual(holds([(.interacting, true), (.interacting, false), (.decelerating, false), (.idle, false)]),
                       [true, true, true, false])
    }

    /// INF-7482: with the keyboard down, a drag's start and stop never change the hold, whose every change re-ran the
    /// whole card at each start and stop of a scroll and made scrolling a card jitter.
    func testScrollWithTheKeyboardDownHoldsNothing() {
        XCTAssertEqual(holds([(.interacting, false), (.decelerating, false), (.idle, false),
                              (.interacting, false), (.idle, false)]),
                       [false, false, false, false, false])
    }
}
