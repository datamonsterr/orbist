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
        let pairingID = rawID.flatMap { isValidPairingId($0) ? $0 : nil }
        return PhoneWorkspaceWelcome(
            hasOrbistWorkspace: listed.contains(PhoneWorkspaceContract.orbistWorkspace),
            hasOrbistKeyedAsks: listed.contains(PhoneWorkspaceContract.orbistKeyedAsks),
            orbistPairingId: pairingID
        )
    }

    private static func isValidPairingId(_ id: String) -> Bool {
        guard !id.isEmpty else { return false }
        return !id.unicodeScalars.contains {
            CharacterSet.whitespacesAndNewlines.contains($0) || CharacterSet.controlCharacters.contains($0)
        }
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
        images: [[String: Any]] = []
    ) -> [String: Any] {
        var payload: [String: Any] = ["text": text]
        if let focusedProjectId, !focusedProjectId.isEmpty { payload["focusedProjectId"] = focusedProjectId }
        if let key, !key.isEmpty { payload["key"] = key }
        if let replaces, !replaces.isEmpty { payload["replaces"] = replaces }
        if !images.isEmpty { payload["images"] = images }
        return payload
    }
}

/// Pure scope/event policy for workspace-v1 sessions, shared by `ReadOnlySession` and portable unit tests.
public enum PhoneWorkspaceEventPolicy {
    public enum FirstmateStateEffect: Equatable, Sendable {
        case apply(busy: Bool, supersedePending: Bool)
        case refreshAggregateState
        case ignore
    }

    /// Defer scoped `lastTurn` and `conversationState` until the initial board reconciles a saved focus.
    public static func shouldDeferScopedRead(
        homeSupportsWorkspace: Bool,
        boardLoaded: Bool,
        savedProjectFocus: String?,
        channel: String
    ) -> Bool {
        guard homeSupportsWorkspace, !boardLoaded, savedProjectFocus != nil else { return false }
        return channel == PhoneRequest.lastTurn.rawValue || channel == PhoneRequest.conversationState.rawValue
    }

    /// Prevents pre-board conversation/converse asks from silently widening to aggregate/Global while a project focus is saved.
    public static func shouldDeferPreBoardAsk(
        homeSupportsWorkspace: Bool,
        boardLoaded: Bool,
        savedProjectFocus: String?,
        channel: String,
        focusedOrProjectId: String?
    ) -> Bool {
        guard homeSupportsWorkspace, !boardLoaded, savedProjectFocus != nil else { return false }
        guard focusedOrProjectId == nil else { return false }
        return channel == PhoneRequest.converse.rawValue
            || channel == PhoneRequest.conversation.rawValue
            || channel == PhoneRequest.lastTurn.rawValue
            || channel == PhoneRequest.conversationState.rawValue
    }

    /// All projects (`focus == nil`) refreshes on any `user_turn` / `firstmate_reply`; focused views ignore other scopes.
    public static func shouldRefreshOnConversationEvent(focus: String?, eventProjectId: String?) -> Bool {
        guard let focus else { return true }
        return eventProjectId == nil || eventProjectId == focus
    }

    /// All projects refreshes on any task/board event; focused views ignore events for other projects.
    public static func shouldRefreshOnTaskEvent(focus: String?, eventProjectId: String?) -> Bool {
        guard let focus else { return true }
        return eventProjectId == nil || eventProjectId == focus
    }

    /// Decides how a workspace-v1 `firstmate_state` event updates busy state and pending reads.
    public static func firstmateState(
        focus: String?,
        eventProjectId: String?,
        busy: Bool
    ) -> FirstmateStateEffect {
        if let focus {
            guard eventProjectId == focus else { return .ignore }
            return .apply(busy: busy, supersedePending: true)
        }
        if eventProjectId != nil, !busy {
            // One project becoming idle does not prove other projects are idle; re-read aggregate state.
            return .refreshAggregateState
        }
        return .apply(busy: busy, supersedePending: true)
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
