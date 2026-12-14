import Foundation

/// The first mate's calm listening (calm.ts, docs/renderer.md, "The character"), from the desktop's own numbers: while it
/// listens the rings stand still in the app icon's pose and only their light moves, in a slow breath that rises from
/// off to full in no less than `riseS` and falls in no less than `fallS`, so nothing flashes.
struct CharacterCalm: Sendable, Equatable {
    static var tuning: [String: Double] { CharacterCatalog.shared.calm }
    static var riseS: Double { tuning["riseS"]! }
    static var fallS: Double { tuning["fallS"]! }
    static var breathS: Double { tuning["breathS"]! }
    static var breathMax: Double { tuning["breathMax"]! }
    /// The rings' rest angles (outer, inner): outer point up, inner flat side up.
    static var rest: [Double] { [tuning["restOuter"]!, tuning["restInner"]!] }

    /// The rings' own light, moved only at the fade rates.
    var ring = 0.0
    /// When listening began, seconds on the scene's clock, for the slow breath's phase.
    var listenAt = 0.0
    var wasListening = false

    /// One frame's step of a light toward where it is going, bounded by the fade rates.
    static func fade(_ from: Double, toward target: Double, dt: Double) -> Double {
        from + max(-dt / fallS, min(dt / riseS, target - from))
    }

    /// The slow breath's ring light `since` seconds after listening began.
    static func breath(_ since: Double) -> Double {
        breathMax * (0.5 - 0.5 * cos(since / breathS * 2 * .pi))
    }

    mutating func step(listening: Bool, dt: Double, now: Double) {
        if listening && !wasListening { listenAt = now }
        wasListening = listening
        ring = Self.fade(ring, toward: listening ? Self.breath(now - listenAt) : 0, dt: dt)
    }

    /// The light on ring `ring` (0 outer, 1 inner).
    func light(ring index: Int) -> Double { ring * (index == 0 ? 1 : 0.85) }
}
