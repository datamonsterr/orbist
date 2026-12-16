import Foundation

/// Wire capabilities and limits for the native phone workspace (`docs/mobile-plan.md`, ADR 0007).
public enum PhoneWorkspaceContract {
    public static let orbistWorkspace = "orbist-workspace-v1"
    public static let orbistKeyedAsks = "orbist-keyed-asks-v1"
    public static let globalProjectId = "global"
    public static let maxAskBytes = 16_384
    public static let maxTaskSearchUnits = 200
}

/// Capabilities and pairing identity read from an authenticated welcome frame.
/// Never inferred from `protocolVersion` major alone.
public struct PhoneWorkspaceWelcome: Equatable, Sendable {
    public let hasOrbistWorkspace: Bool
    public let hasOrbistKeyedAsks: Bool
    public let orbistPairingId: String?

    public init(hasOrbistWorkspace: Bool, hasOrbistKeyedAsks: Bool, orbistPairingId: String?) {
        self.hasOrbistWorkspace = hasOrbistWorkspace
        self.hasOrbistKeyedAsks = hasOrbistKeyedAsks
        self.orbistPairingId = orbistPairingId
    }

    public static func read(from frame: [String: Any]) -> PhoneWorkspaceWelcome {
        let listed = Set(PhoneChangeNames.listed(inWelcome: frame))
        let rawID = frame["orbistPairingId"] as? String
        let pairingID = rawID.flatMap { $0.isEmpty ? nil : $0 }
        return PhoneWorkspaceWelcome(
            hasOrbistWorkspace: listed.contains(PhoneWorkspaceContract.orbistWorkspace),
            hasOrbistKeyedAsks: listed.contains(PhoneWorkspaceContract.orbistKeyedAsks),
            orbistPairingId: pairingID
        )
    }
}

/// Scoped coordinator query and send argument builders.
/// Absent `projectId` means aggregate reads and sends to Global; never emits a null focus field.
public enum PhoneScopedQuery {
    public static func args(projectId: String?) -> [[String: Any]] {
        guard let projectId else { return [] }
        return [["projectId": projectId]]
    }

    public static func conversePayload(
        text: String,
        focusedProjectId: String?,
        key: String? = nil,
        replaces: String? = nil,
        pictures: [[String: Any]] = [],
        files: [[String: Any]] = []
    ) -> [String: Any] {
        var payload: [String: Any] = ["text": text]
        if let focusedProjectId { payload["focusedProjectId"] = focusedProjectId }
        if let key, !key.isEmpty { payload["key"] = key }
        if let replaces, !replaces.isEmpty { payload["replaces"] = replaces }
        if !pictures.isEmpty { payload["pictures"] = pictures }
        if !files.isEmpty { payload["files"] = files }
        return payload
    }
}

/// Session-scoped in-memory cache of loaded conversation history per project scope.
public struct PhoneConversationCache: Sendable, Equatable {
    public struct Entry: Sendable, Equatable {
        public let rounds: [PhoneConversationRound]
        public let more: Bool
        public let read: Bool
        public let partial: Bool
        public let readAt: PhoneLastTurn?

        public init(
            rounds: [PhoneConversationRound],
            more: Bool,
            read: Bool,
            partial: Bool,
            readAt: PhoneLastTurn?
        ) {
            self.rounds = rounds
            self.more = more
            self.read = read
            self.partial = partial
            self.readAt = readAt
        }
    }

    private struct ScopeKey: Hashable, Sendable {
        let projectId: String?
    }

    private var entries: [ScopeKey: Entry] = [:]

    public init() {}

    public mutating func store(_ entry: Entry, for scope: String?) {
        entries[ScopeKey(projectId: scope)] = entry
    }

    public func entry(for scope: String?) -> Entry? {
        entries[ScopeKey(projectId: scope)]
    }

    public mutating func remove(for scope: String?) {
        entries.removeValue(forKey: ScopeKey(projectId: scope))
    }

    public mutating func clear() {
        entries.removeAll()
    }
}
