import Foundation
import Security

/// INF-7417, piece 1 of INF-7404's approved plan (docs/ios.md, "The Home Screen widget"): what the Home Screen widget
/// draws, kept apart from the rest of the phone's code so the notification part (INF-7404 piece 3) can write it while
/// linking this alone, as it links InfinitaryPush alone; the widget part links all of InfinitaryKit for its words. It
/// holds only what Home already shows: the computer shown, when its facts were true, the two totals the project
/// filter gives, how many cards Home holds open, up to four of them and up to three working tasks, and the colors the
/// app draws in.
public struct PhoneGlance: Codable, Equatable, Sendable {
    /// The record's shape; a reader skips a record of another shape and draws none.
    public static let version = 1
    public static let cardLimit = 4
    public static let taskLimit = 3

    public var v: Int
    /// The computer the app shows, or nil once the phone has joined none (or left the last one), when the widget says
    /// to open Orbist.
    public var computer: Computer?
    /// When these facts were true, in seconds since 1970.
    public var at: Double
    /// `PhoneProjectFocus.pills(board)`'s totals: every project on the computer shown.
    public var waiting: Int
    public var working: Int
    /// How many cards Home holds open, minimized ones left out: the widget's "+N more" counts from it, since a task can
    /// wait with more than one card and the first mate's notes wait with no task.
    public var open: Int
    /// The open stack's newest first, at most `cardLimit`.
    public var cards: [Card]
    /// Working tasks, at most `taskLimit`.
    public var tasks: [Task]
    /// The app's colors in each base, so the widget wears the phone's theme; nil draws the built-in look.
    public var colors: Colors?

    public struct Computer: Codable, Equatable, Sendable {
        public var pin: String
        public var name: String
        public init(pin: String, name: String) { self.pin = pin; self.name = name }
    }

    public struct Card: Codable, Equatable, Sendable {
        public var id: String
        public var task: String?
        /// The card's task key, such as WEB-212.
        public var key: String?
        public var title: String
        /// What the card asks, as a code the widget words: `merge`, `decision` or `note`.
        public var ask: Ask
        /// The name of its task's project.
        public var project: String?
        public init(id: String, task: String?, key: String?, title: String, ask: Ask, project: String?) {
            self.id = id; self.task = task; self.key = key; self.title = title; self.ask = ask; self.project = project
        }
    }

    public enum Ask: String, Codable, Sendable { case merge, decision, note }

    public struct Task: Codable, Equatable, Sendable {
        public var id: String
        public var key: String
        public var title: String
        public init(id: String, key: String, title: String) { self.id = id; self.key = key; self.title = title }
    }

    public struct Colors: Codable, Equatable, Sendable {
        public var dark: Palette
        public var light: Palette
        public init(dark: Palette, light: Palette) { self.dark = dark; self.light = light }
    }

    /// The handful of the app's colors the widget draws with, each `#rrggbbaa`.
    public struct Palette: Codable, Equatable, Sendable {
        public var background, surface, line, text, secondary, muted, accent, hot, wire, wireDim: String
        public init(background: String, surface: String, line: String, text: String, secondary: String, muted: String,
                    accent: String, hot: String, wire: String, wireDim: String) {
            self.background = background; self.surface = surface; self.line = line; self.text = text
            self.secondary = secondary; self.muted = muted; self.accent = accent; self.hot = hot
            self.wire = wire; self.wireDim = wireDim
        }
    }

    public init(computer: Computer?, at: Double, waiting: Int, working: Int, open: Int, cards: [Card], tasks: [Task],
                colors: Colors?) {
        v = Self.version
        self.computer = computer; self.at = at; self.waiting = waiting; self.working = working; self.open = open
        self.cards = Array(cards.prefix(Self.cardLimit)); self.tasks = Array(tasks.prefix(Self.taskLimit))
        self.colors = colors
    }

    /// A record for a phone that shows no computer: nothing waits, nothing works, nothing is named.
    public static func none(at: Double, colors: Colors?) -> PhoneGlance {
        PhoneGlance(computer: nil, at: at, waiting: 0, working: 0, open: 0, cards: [], tasks: [], colors: colors)
    }

    /// Whose facts a slot holds: the app's own, or the computer's pushes, so neither overwrites the other's facts.
    public enum Slot: String, CaseIterable, Sendable {
        /// Written only by the app, on each change of the board or the cards while it shows a computer.
        case app
        /// Written only from the computer's pushes (INF-7419): the notification part from each card push, and the app
        /// from each withdrawal it takes in the background, each only for the computer the app slot names and with
        /// facts newer than the slot holds of it (`PhoneGlanceStore.keepPushed`); emptied when no computer shows.
        case push
    }

    /// What the widget draws from the two slots: the app's record names the computer shown, and a push record counts
    /// only for that computer, and only when its facts are newer. With no app record nothing is drawn as known.
    public static func shown(app: PhoneGlance?, push: PhoneGlance?) -> PhoneGlance? {
        guard let app else { return nil }
        guard let push, let pin = app.computer?.pin, push.computer?.pin == pin, push.at > app.at else { return app }
        var newer = push
        // The theme is the app's choice; a push never carries it.
        newer.colors = app.colors
        return newer
    }
}

/// INF-7419, piece 3 of INF-7404's approved plan: what the computer adds to each sealed card push and withdrawal
/// (`phonePushGlanceSchema`, docs/phone-push.md, "What the widget is told"), read from the same board and cards the app
/// reads, as they were when the push went.
extension PhoneGlance {
    public struct Pushed: Decodable, Equatable, Sendable {
        /// When these facts were true, in milliseconds by the computer's clock.
        public let at: Double
        public let waiting: Int
        public let working: Int
        public let open: Int
        public let cards: [Card]
        public let tasks: [Task]
    }

    /// The push slot's record for the computer whose key opened the push. The theme stays the app's (`shown`).
    public init(pushed: Pushed, computer: Computer) {
        self.init(computer: computer, at: pushed.at / 1000, waiting: pushed.waiting, working: pushed.working,
                  open: pushed.open, cards: pushed.cards, tasks: pushed.tasks, colors: nil)
    }
}

/// INF-7417: where the widget's taps lead. Each link carries ids only, never a title, and the app opens it.
public enum PhoneGlanceLink: Equatable, Sendable {
    /// A waiting card on the computer named, opened on Home as a notification's tap opens it.
    case card(id: String, computer: String)
    /// A working task's record in Tasks, on the computer named.
    case task(id: String, computer: String)
    /// Home, with the message box ready to type.
    case message
    /// Home.
    case home

    // i18n-exempt: the link's scheme, host and paths, never shown
    static let scheme = "orbist", host = "open"

    public var url: URL {
        var parts = URLComponents()
        parts.scheme = Self.scheme
        parts.host = Self.host
        switch self {
        case .card(let id, let computer):
            parts.percentEncodedPath = "/card/" + Self.escaped(id)
            parts.queryItems = [URLQueryItem(name: "computer", value: computer)]
        case .task(let id, let computer):
            parts.percentEncodedPath = "/task/" + Self.escaped(id)
            parts.queryItems = [URLQueryItem(name: "computer", value: computer)]
        case .message: parts.path = "/message"
        case .home: parts.path = "/home"
        }
        return parts.url!
    }

    /// The link a URL names, or nil for any other URL, such as a join link.
    public init?(_ url: URL) {
        guard let parts = URLComponents(url: url, resolvingAgainstBaseURL: false), parts.scheme == Self.scheme,
              parts.host == Self.host else { return nil }
        let path = parts.percentEncodedPath.split(separator: "/", omittingEmptySubsequences: true).map(String.init)
        let computer = parts.queryItems?.first { $0.name == "computer" }?.value
        switch (path.first, path.count) {
        case ("card", 2):
            guard let id = path[1].removingPercentEncoding, !id.isEmpty, let computer, !computer.isEmpty else { return nil }
            self = .card(id: id, computer: computer)
        case ("task", 2):
            guard let id = path[1].removingPercentEncoding, !id.isEmpty, let computer, !computer.isEmpty else { return nil }
            self = .task(id: id, computer: computer)
        case ("message", 1): self = .message
        case ("home", 1): self = .home
        default: return nil
        }
    }

    private static func escaped(_ id: String) -> String {
        var allowed = CharacterSet.urlPathAllowed
        allowed.remove("/")
        return id.addingPercentEncoding(withAllowedCharacters: allowed) ?? id
    }
}

/// INF-7417: the record's two slots in the glance keychain group the app shares with its widget part, and INF-7419 with
/// its notification part, apart from the app's own group and the push group, so the widget reaches this record alone. It stays on this device, never
/// synchronizes, and opens after the first unlock, so the widget draws while the phone is locked after that.
public enum PhoneGlanceStore {
    static let service = "com.orbist.app.phone-glance"
    /// The team-prefixed glance group the app's, the widget part's and the notification part's entitlements list.
    #if targetEnvironment(simulator)
    public static let group = "ORBISTSIM0.com.orbist.app.glance"
    #else
    public static let group = (Bundle.main.object(forInfoDictionaryKey: "OrbistAppIdentifierPrefix") as? String ?? "") + "com.orbist.app.glance"
    #endif

    static func query(_ slot: PhoneGlance.Slot) -> [String: Any] {
        [kSecClass as String: kSecClassGenericPassword, kSecAttrService as String: service,
         kSecAttrAccount as String: slot.rawValue, kSecAttrAccessGroup as String: group,
         kSecAttrSynchronizable as String: false]
    }

    /// The Keychain could not read or write the record now, such as before the phone's first unlock.
    public struct Unreadable: Error {
        public let status: OSStatus
    }

    /// The slot's record, nil when none is kept or the one kept is of another shape; it throws when the Keychain cannot
    /// answer now.
    public static func read(_ slot: PhoneGlance.Slot) throws -> PhoneGlance? {
        var item: CFTypeRef?
        var ask = query(slot); ask[kSecReturnData as String] = true
        let status = SecItemCopyMatching(ask as CFDictionary, &item)
        if status == errSecItemNotFound { return nil }
        guard status == errSecSuccess, let data = item as? Data else { throw Unreadable(status: status) }
        return PhoneGlanceCoding.decode(data)
    }

    /// What the widget draws now: `PhoneGlance.shown` over both slots; nil when no record can be read.
    public static func shown() -> PhoneGlance? {
        PhoneGlance.shown(app: (try? read(.app)) ?? nil, push: (try? read(.push)) ?? nil)
    }

    /// INF-7419: writes a push's `glance` to the push slot only when it names the computer the app slot names, since
    /// the widget follows the computer the app shows, and its facts are newer than the push slot holds of that computer,
    /// since Apple may deliver an older push after a newer one; times are compared only within one computer's clock.
    /// True when it wrote. A slot the Keychain cannot read now is not written.
    @discardableResult public static func keepPushed(_ glance: PhoneGlance) throws -> Bool {
        try keepPushed(glance, shown: { try read(.app) }, kept: { try read(.push) }, save: { try save($0, in: .push) })
    }

    /// `keepPushed(_:)` over any slots' reads and write.
    @discardableResult public static func keepPushed(_ glance: PhoneGlance, shown: () throws -> PhoneGlance?,
                                                     kept: () throws -> PhoneGlance?,
                                                     save: (PhoneGlance) throws -> Void) throws -> Bool {
        guard let computer = glance.computer, try shown()?.computer?.pin == computer.pin else { return false }
        if let kept = try kept(), kept.computer?.pin == computer.pin, kept.at >= glance.at { return false }
        try save(glance)
        return true
    }

    /// INF-7419: no computer shows, as after leaving or forgetting one and at a first launch: the push slot is emptied
    /// so no card or task title of a computer the phone let go of stays in the Keychain, then `none` is written as the
    /// app's record. A push slot the Keychain cannot empty now is emptied at the next call; the app's write still throws.
    public static func showNone(_ none: PhoneGlance, saveApp: (PhoneGlance) throws -> Void,
                                forgetPushed: () throws -> Void) throws {
        try? forgetPushed()
        try saveApp(none)
    }

    /// INF-7419: a computer the app does not show was forgotten. While the app slot still names it, as when the phone
    /// switched to a computer whose board is not read yet, no computer shows (`showNone`); otherwise the push slot is
    /// emptied when it names that computer and kept when it names another. Either way its titles leave the Keychain.
    public static func forgot(_ pin: String, shown: () throws -> PhoneGlance?, kept: () throws -> PhoneGlance?,
                              showNone: () throws -> Void, forgetPushed: () throws -> Void) throws {
        if try shown()?.computer?.pin == pin { return try showNone() }
        if try kept()?.computer?.pin == pin { try forgetPushed() }
    }

    /// Empties the slot; it throws unless the Keychain confirmed the slot holds nothing.
    public static func forget(_ slot: PhoneGlance.Slot) throws {
        let status = SecItemDelete(query(slot) as CFDictionary)
        guard status == errSecSuccess || status == errSecItemNotFound else { throw Unreadable(status: status) }
    }

    /// Writes the slot; it throws unless the Keychain confirmed the write.
    public static func save(_ glance: PhoneGlance, in slot: PhoneGlance.Slot) throws {
        let data = try PhoneGlanceCoding.encode(glance)
        let found = SecItemUpdate(query(slot) as CFDictionary, [kSecValueData as String: data] as CFDictionary)
        if found == errSecSuccess { return }
        guard found == errSecItemNotFound else { throw Unreadable(status: found) }
        var add = query(slot)
        add[kSecValueData as String] = data
        add[kSecAttrAccessible as String] = kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly
        let added = SecItemAdd(add as CFDictionary, nil)
        guard added == errSecSuccess else { throw Unreadable(status: added) }
    }
}

/// The record's bytes in the Keychain: JSON, read only when its version is this build's.
public enum PhoneGlanceCoding {
    public static func encode(_ glance: PhoneGlance) throws -> Data { try JSONEncoder().encode(glance) }

    public static func decode(_ data: Data) -> PhoneGlance? {
        guard let glance = try? JSONDecoder().decode(PhoneGlance.self, from: data), glance.v == PhoneGlance.version else { return nil }
        return glance
    }
}
