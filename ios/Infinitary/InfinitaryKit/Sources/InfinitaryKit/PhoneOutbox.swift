import Foundation

/// Bounds enforced by `PhoneOutbox` for queued asks and cached conversation rounds.
public enum PhoneOutboxLimits {
    public static let maxTextUTF8Bytes = 16_384
    public static let maxPendingCount = 50
    public static let maxPendingTotalUTF8Bytes = 256 * 1024
    public static let maxCachedRoundsPerScope = 60
    public static let maxCachedRoundsTotal = 120
    public static let maxIdentifierUTF8Bytes = 256
    public static let maxProjectKeyUTF8Bytes = 64
    public static let maxProjectNameUTF8Bytes = 512
    public static let maxSafeCodeUTF8Bytes = 128
}

/// Pinned (host, phone) pair that owns one durable outbox state.
public struct PhoneOutboxIdentity: Codable, Equatable, Hashable, Sendable {
    public let hostPin: String
    public let phonePin: String

    public init?(hostPin: String, phonePin: String) {
        let host = hostPin.trimmingCharacters(in: .whitespacesAndNewlines)
        let phone = phonePin.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !host.isEmpty, !phone.isEmpty,
              host.utf8.count <= PhoneOutboxLimits.maxIdentifierUTF8Bytes,
              phone.utf8.count <= PhoneOutboxLimits.maxIdentifierUTF8Bytes
        else { return nil }
        self.hostPin = host
        self.phonePin = phone
    }
}

/// Distinct conversation/ask scopes: absent aggregate (`allProjects`), `global`, or a specific `project`.
public enum PhoneOutboxScope: Codable, Equatable, Hashable, Sendable {
    case allProjects
    case global
    case project(id: String)

    public static func focused(_ projectID: String?) -> PhoneOutboxScope {
        guard let raw = projectID?.trimmingCharacters(in: .whitespacesAndNewlines), !raw.isEmpty else {
            return .allProjects
        }
        if raw == "global" { return .global }
        return .project(id: raw)
    }

    public var projectID: String? {
        switch self {
        case .allProjects: return nil
        case .global: return "global"
        case .project(let id): return id
        }
    }

    /// `focusedProjectId` wire value for `inf:converse`: omitted for `.allProjects` and `.global`.
    public var wireFocusedProjectId: String? {
        switch self {
        case .allProjects, .global: return nil
        case .project(let id): return id
        }
    }

    /// Whether this scope belongs in the Everything pending list under `filterFocus`.
    public func matches(filterFocus: String?) -> Bool {
        guard let filterFocus, !filterFocus.isEmpty else { return true }
        if filterFocus == "global" {
            return self == .global || self == .allProjects
        }
        return self == .project(id: filterFocus)
    }
}

/// Minimal project metadata kept for offline scope display and reconnect verification.
public struct PhoneOutboxProject: Codable, Equatable, Hashable, Sendable, Identifiable {
    public let id: String
    public let key: String
    public let name: String

    public init?(id: String, key: String, name: String) {
        let trimmedID = id.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmedID.isEmpty,
              trimmedID.utf8.count <= PhoneOutboxLimits.maxIdentifierUTF8Bytes,
              key.utf8.count <= PhoneOutboxLimits.maxProjectKeyUTF8Bytes,
              name.utf8.count <= PhoneOutboxLimits.maxProjectNameUTF8Bytes
        else { return nil }
        self.id = trimmedID
        self.key = key
        self.name = name
    }
}

/// Verified session grant supplied by D2 on an authenticated protocol-16 connection.
public struct PhoneOutboxGrant: Codable, Equatable, Sendable {
    public static let workspaceCapability = "orbist-workspace-v1"
    public static let keyedAsksCapability = "orbist-keyed-asks-v1"

    public let identity: PhoneOutboxIdentity
    public let pairingID: String
    public let fullAccess: Bool
    public let capabilities: Set<String>
    public let projects: [PhoneOutboxProject]
    public let contactAtMs: Int64

    public init(
        identity: PhoneOutboxIdentity,
        pairingID: String,
        fullAccess: Bool,
        capabilities: Set<String>,
        projects: [PhoneOutboxProject],
        contactAtMs: Int64
    ) {
        self.identity = identity
        self.pairingID = pairingID
        self.fullAccess = fullAccess
        self.capabilities = capabilities
        self.projects = projects
        self.contactAtMs = contactAtMs
    }

    public var normalizedPairingID: String? {
        pairingID.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty ? nil : pairingID
    }

    public var supportsOfflineQueue: Bool {
        fullAccess
            && normalizedPairingID != nil
            && capabilities.contains(Self.workspaceCapability)
            && capabilities.contains(Self.keyedAsksCapability)
    }
}

/// Safe refusal codes for terminal pending asks (never contains private text).
public enum PhoneOutboxRefusalReason: Codable, Equatable, Hashable, Sendable {
    case expired
    case revoked
    case homeChanged
    case superseded
    case invalid
    case projectVanished
    case safeCode(String)

    public static func sanitizedCode(_ raw: String) -> PhoneOutboxRefusalReason {
        let cleaned = raw
            .components(separatedBy: .whitespacesAndNewlines)
            .filter { !$0.isEmpty }
            .joined(separator: "_")
        let limited = String(cleaned.utf8.prefix(PhoneOutboxLimits.maxSafeCodeUTF8Bytes)) ?? "rejected"
        return .safeCode(limited.isEmpty ? "rejected" : limited)
    }
}

/// Lifecycle status of a pending offline ask.
public enum PhoneOutboxAskStatus: Codable, Equatable, Hashable, Sendable {
    case queued
    case uncertain
    case refused(PhoneOutboxRefusalReason)
}

/// One queued or terminal offline text ask bound to its original immutable scope and UUID key.
public struct PhoneOutboxAsk: Codable, Equatable, Hashable, Sendable, Identifiable {
    public let id: String
    public var key: String { id }
    public let text: String
    public let scope: PhoneOutboxScope
    public let createdAtMs: Int64
    public internal(set) var status: PhoneOutboxAskStatus
    public internal(set) var uncertainSinceMs: Int64?
}

/// Text and original immutable scope recovered from a terminal entry back into a local draft.
public struct PhoneOutboxDraftRecovery: Equatable, Sendable {
    public let text: String
    public let scope: PhoneOutboxScope
}

/// Active dispatch lease returned to D2 after durably marking the ask `.uncertain`.
public struct PhoneOutboxDispatch: Equatable, Sendable {
    public let askID: String
    public var key: String { askID }
    public let text: String
    public let scope: PhoneOutboxScope
    let token: UUID
    let epoch: UInt64
}

/// Bounded text-only conversation round cached per scope for offline reading.
public struct PhoneOutboxCachedRound: Codable, Equatable, Hashable, Sendable, Identifiable {
    public let id: String
    public let atMs: Int64
    public let you: String
    public let reply: String?

    public init?(id: String, atMs: Int64, you: String, reply: String? = nil) {
        let trimmedID = id.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmedID.isEmpty,
              trimmedID.utf8.count <= PhoneOutboxLimits.maxIdentifierUTF8Bytes,
              you.utf8.count <= PhoneOutboxLimits.maxTextUTF8Bytes,
              (reply?.utf8.count ?? 0) <= PhoneOutboxLimits.maxTextUTF8Bytes
        else { return nil }
        self.id = trimmedID
        self.atMs = atMs
        self.you = you
        self.reply = reply
    }
}

public struct DeviceTrust: Codable, Equatable, Sendable {
    public struct Row: Codable, Equatable, Sendable, Identifiable {
        public let id: String
        public let name: String
        public let role: String?
        public let device: String?
    }
    public let revision: UInt64
    public let devices: [Row]
    public let challenges: [Row]
}

public struct LostDevice: Codable, Equatable, Sendable {
    let key: String
    let device: String
    let revision: UInt64
    let notify: Bool
}

/// Read-only snapshot of the current outbox state.
public struct PhoneOutboxSnapshot: Equatable, Sendable {
    public let identity: PhoneOutboxIdentity?
    public let pairingID: String?
    public let canQueueOffline: Bool
    public let identityBlocked: Bool
    public let lastContactAtMs: Int64?
    public let projects: [PhoneOutboxProject]
    public let pending: [PhoneOutboxAsk]
    public let hasActiveDispatch: Bool
    public let trust: DeviceTrust?
    public let lost: LostDevice?
}

public enum PhoneOutboxError: Error, Equatable, Sendable {
    case storageUnavailable
    case storageCorrupt
    case writeFailed
    case notPaired
    case identityMismatch
    case identityBlocked
    case offlineQueueUnsupported
    case emptyText
    case textTooLong(utf8Bytes: Int, limit: Int)
    case queueFull
    case dispatchInProgress
    case askNotFound
    case invalidStateTransition
    case projectVanished(String)
    case purged
}

/// Backing storage abstraction injected into `PhoneOutbox`.
public protocol PhoneOutboxBackingStore: Sendable {
    func load() throws -> Data?
    func save(_ data: Data) throws
    func erase() throws
}

/// Durable, per-(host pin, phone pin) encrypted outbox and scoped text-only conversation cache.
public actor PhoneOutbox {
    private struct ScopeHistoryEntry: Codable, Equatable, Sendable {
        var scope: PhoneOutboxScope
        var rounds: [PhoneOutboxCachedRound]
    }

    private struct Record: Codable, Equatable, Sendable {
        static let currentVersion = 1

        var version: Int = currentVersion
        var epoch: UInt64 = 1
        var pendingPurge: Bool = false
        var identity: PhoneOutboxIdentity?
        var pairingID: String?
        var canQueueOffline: Bool = false
        var identityBlocked: Bool = false
        var lastContactAtMs: Int64?
        var projects: [PhoneOutboxProject] = []
        var pending: [PhoneOutboxAsk] = []
        var history: [ScopeHistoryEntry] = []
        var trust: DeviceTrust?
        var lost: LostDevice?

        static func empty(epoch: UInt64 = 1) -> Record {
            Record(epoch: epoch)
        }
    }

    private enum LoadState: Sendable {
        case unloaded
        case loaded(Record)
        case failed(PhoneOutboxError)
    }

    private struct ActiveDispatch: Sendable {
        let askID: String
        let token: UUID
        let epoch: UInt64
    }

    private let store: any PhoneOutboxBackingStore
    private var loadState: LoadState = .unloaded
    private var activeDispatch: ActiveDispatch?
    private var securityLockout = false
    private var closed = false

    public init(store: any PhoneOutboxBackingStore) {
        self.store = store
    }

    /// Loads persisted state from the backing store and completes any interrupted purge.
    public func restore() throws -> PhoneOutboxSnapshot {
        if closed {
            throw PhoneOutboxError.purged
        }
        if securityLockout {
            throw PhoneOutboxError.writeFailed
        }
        let raw: Data?
        do {
            raw = try store.load()
        } catch let error as PhoneOutboxError {
            loadState = .failed(error)
            activeDispatch = nil
            throw error
        } catch {
            loadState = .failed(.storageUnavailable)
            activeDispatch = nil
            throw PhoneOutboxError.storageUnavailable
        }

        guard let raw else {
            let empty = Record.empty()
            loadState = .loaded(empty)
            activeDispatch = nil
            return makeSnapshot(empty)
        }

        let record: Record
        do {
            record = try JSONDecoder().decode(Record.self, from: raw)
        } catch {
            loadState = .failed(.storageCorrupt)
            activeDispatch = nil
            throw PhoneOutboxError.storageCorrupt
        }

        guard record.version == Record.currentVersion else {
            loadState = .failed(.storageCorrupt)
            activeDispatch = nil
            throw PhoneOutboxError.storageCorrupt
        }

        if record.pendingPurge {
            do {
                try store.erase()
            } catch {
                loadState = .failed(.storageUnavailable)
                activeDispatch = nil
                throw PhoneOutboxError.storageUnavailable
            }
            let cleared = Record.empty(epoch: record.epoch &+ 1)
            loadState = .loaded(cleared)
            activeDispatch = nil
            return makeSnapshot(cleared)
        }

        loadState = .loaded(record)
        activeDispatch = nil
        return makeSnapshot(record)
    }

    public func snapshot() throws -> PhoneOutboxSnapshot {
        makeSnapshot(try requireLoaded())
    }

    /// Records a verified session grant from D2. Marks queued/uncertain asks `homeChanged`
    /// if the host/phone identity or nonempty pairing ID unexpectedly changed without `rePair`.
    public func recordVerifiedSession(_ grant: PhoneOutboxGrant) throws -> PhoneOutboxSnapshot {
        var record = try requireLoaded()

        if let existingIdentity = record.identity, existingIdentity != grant.identity {
            try applyIdentityChanged(&record)
            throw PhoneOutboxError.identityMismatch
        }

        let incomingPairing = grant.normalizedPairingID
        if let existingPairing = record.pairingID, existingPairing != incomingPairing {
            try applyIdentityChanged(&record)
            throw PhoneOutboxError.identityMismatch
        }

        let wasQueueable = record.canQueueOffline
        let downgradedToReadOnly = !grant.fullAccess
        record.identity = grant.identity
        record.pairingID = incomingPairing
        record.canQueueOffline = grant.supportsOfflineQueue
        record.identityBlocked = false
        record.lastContactAtMs = grant.contactAtMs
        record.projects = grant.projects
        if downgradedToReadOnly {
            var revokedAny = false
            for idx in record.pending.indices {
                switch record.pending[idx].status {
                case .queued, .uncertain:
                    record.pending[idx].status = .refused(.revoked)
                    revokedAny = true
                case .refused:
                    break
                }
            }
            if revokedAny || activeDispatch != nil {
                activeDispatch = nil
                record.epoch &+= 1
            }
        }
        if (wasQueueable && !record.canQueueOffline) || downgradedToReadOnly {
            try persistSecurityUpdate(record)
        } else {
            try persist(record)
        }
        return makeSnapshot(record)
    }

    /// Explicitly marks the outbox blocked due to a changed host identity.
    public func markIdentityChanged() throws -> PhoneOutboxSnapshot {
        var record = try requireLoaded()
        try applyIdentityChanged(&record)
        return makeSnapshot(record)
    }

    /// Enqueues non-blank trimmed text (<= 16,384 UTF-8 bytes) with an immutable scope and stable UUID.
    public func enqueue(text: String, scope: PhoneOutboxScope, nowMs: Int64) throws -> PhoneOutboxAsk {
        var record = try requireLoaded()
        guard record.identity != nil else { throw PhoneOutboxError.notPaired }
        guard !record.identityBlocked else { throw PhoneOutboxError.identityBlocked }
        guard record.canQueueOffline else { throw PhoneOutboxError.offlineQueueUnsupported }

        if case .project(let pid) = scope, pid.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
            throw PhoneOutboxError.invalidStateTransition
        }

        let trimmed = text.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { throw PhoneOutboxError.emptyText }

        let byteCount = trimmed.utf8.count
        guard byteCount <= PhoneOutboxLimits.maxTextUTF8Bytes else {
            throw PhoneOutboxError.textTooLong(utf8Bytes: byteCount, limit: PhoneOutboxLimits.maxTextUTF8Bytes)
        }

        let currentTotalBytes = record.pending.reduce(0) { $0 + $1.text.utf8.count }
        guard record.pending.count < PhoneOutboxLimits.maxPendingCount,
              currentTotalBytes + byteCount <= PhoneOutboxLimits.maxPendingTotalUTF8Bytes
        else {
            throw PhoneOutboxError.queueFull
        }

        let existingIDs = Set(record.pending.map(\.id))
        var askID = UUID().uuidString.lowercased()
        while existingIDs.contains(askID) {
            askID = UUID().uuidString.lowercased()
        }

        let ask = PhoneOutboxAsk(
            id: askID,
            text: trimmed,
            scope: scope,
            createdAtMs: nowMs,
            status: .queued,
            uncertainSinceMs: nil
        )
        record.pending.append(ask)
        try persist(record)
        return ask
    }

    /// Begins the next FIFO `.queued` send against a fresh verified grant, durably marking it `.uncertain` first.
    public func beginNextSend(verified: PhoneOutboxGrant, nowMs: Int64) throws -> PhoneOutboxDispatch? {
        var record = try requireLoaded()
        try validateDispatchGrant(verified, against: &record)

        record.lastContactAtMs = verified.contactAtMs
        record.projects = verified.projects

        let validProjectIDs = Set(verified.projects.map(\.id))
        var mutated = false

        for idx in record.pending.indices {
            guard record.pending[idx].status == .queued else { continue }
            if case .project(let pid) = record.pending[idx].scope, !validProjectIDs.contains(pid) {
                record.pending[idx].status = .refused(.projectVanished)
                mutated = true
                continue
            }

            let ask = record.pending[idx]
            record.pending[idx].status = .uncertain
            record.pending[idx].uncertainSinceMs = nowMs
            try persist(record)

            let token = UUID()
            activeDispatch = ActiveDispatch(askID: ask.id, token: token, epoch: record.epoch)
            return PhoneOutboxDispatch(
                askID: ask.id,
                text: ask.text,
                scope: ask.scope,
                token: token,
                epoch: record.epoch
            )
        }

        if mutated {
            try persist(record)
        }
        return nil
    }

    /// Explicitly retries an `.uncertain` ask with its exact original key, scope, and text.
    public func retryUncertain(askID: String, verified: PhoneOutboxGrant, nowMs: Int64) throws -> PhoneOutboxDispatch {
        var record = try requireLoaded()
        try validateDispatchGrant(verified, against: &record)

        guard let idx = record.pending.firstIndex(where: { $0.id == askID }) else {
            throw PhoneOutboxError.askNotFound
        }
        guard record.pending[idx].status == .uncertain else {
            throw PhoneOutboxError.invalidStateTransition
        }

        if case .project(let pid) = record.pending[idx].scope,
           !verified.projects.contains(where: { $0.id == pid }) {
            record.pending[idx].status = .refused(.projectVanished)
            try persist(record)
            throw PhoneOutboxError.projectVanished(pid)
        }

        record.pending[idx].uncertainSinceMs = nowMs
        try persist(record)

        let ask = record.pending[idx]
        let token = UUID()
        activeDispatch = ActiveDispatch(askID: ask.id, token: token, epoch: record.epoch)
        return PhoneOutboxDispatch(
            askID: ask.id,
            text: ask.text,
            scope: ask.scope,
            token: token,
            epoch: record.epoch
        )
    }

    /// Confirms delivery of the active dispatch, removing only its corresponding pending entry.
    public func confirmSent(dispatch: PhoneOutboxDispatch) throws {
        guard case .loaded(var record) = loadState,
              activeDispatch?.token == dispatch.token,
              record.epoch == dispatch.epoch
        else { return }

        activeDispatch = nil
        record.pending.removeAll { $0.id == dispatch.askID }
        try persist(record)
    }

    /// Marks the active dispatch terminal with a safe refusal reason.
    public func failSend(dispatch: PhoneOutboxDispatch, reason: PhoneOutboxRefusalReason) throws {
        guard case .loaded(var record) = loadState,
              activeDispatch?.token == dispatch.token,
              record.epoch == dispatch.epoch
        else { return }

        activeDispatch = nil
        if let idx = record.pending.firstIndex(where: { $0.id == dispatch.askID }) {
            let safeReason: PhoneOutboxRefusalReason
            if case .safeCode(let raw) = reason {
                safeReason = PhoneOutboxRefusalReason.sanitizedCode(raw)
            } else {
                safeReason = reason
            }
            record.pending[idx].status = .refused(safeReason)
            try persist(record)
        }
    }

    /// Releases the active dispatch lease after transport loss while leaving the ask `.uncertain`.
    public func markTransportLost(dispatch: PhoneOutboxDispatch) throws {
        guard case .loaded(let record) = loadState,
              activeDispatch?.token == dispatch.token,
              record.epoch == dispatch.epoch
        else { return }
        activeDispatch = nil
    }

    /// Recovers text and immutable original scope from a terminal entry for local draft restoration.
    public func recoverTextToDraft(askID: String) throws -> PhoneOutboxDraftRecovery {
        let record = try requireLoaded()
        guard let ask = record.pending.first(where: { $0.id == askID }) else {
            throw PhoneOutboxError.askNotFound
        }
        guard case .refused = ask.status else {
            throw PhoneOutboxError.invalidStateTransition
        }
        return PhoneOutboxDraftRecovery(text: ask.text, scope: ask.scope)
    }

    /// Discards a local pending entry by ID.
    public func discard(askID: String) throws {
        var record = try requireLoaded()
        guard let idx = record.pending.firstIndex(where: { $0.id == askID }) else {
            throw PhoneOutboxError.askNotFound
        }
        if activeDispatch?.askID == askID {
            activeDispatch = nil
            record.epoch &+= 1
        }
        record.pending.remove(at: idx)
        try persist(record)
    }

    /// Merges and bounds text-only conversation rounds for an explicit scope.
    public func cacheRounds(_ rounds: [PhoneOutboxCachedRound], for scope: PhoneOutboxScope) throws {
        var record = try requireLoaded()
        guard record.identity != nil else { throw PhoneOutboxError.notPaired }
        guard !record.identityBlocked else { throw PhoneOutboxError.identityBlocked }

        let existing = record.history.first(where: { $0.scope == scope })?.rounds ?? []
        var byID = Dictionary(existing.map { ($0.id, $0) }, uniquingKeysWith: { _, new in new })
        for round in rounds {
            byID[round.id] = round
        }
        let sorted = Array(
            byID.values.sorted { a, b in
                a.atMs != b.atMs ? a.atMs > b.atMs : a.id > b.id
            }.prefix(PhoneOutboxLimits.maxCachedRoundsPerScope)
        )

        record.history.removeAll { $0.scope == scope }
        if !sorted.isEmpty {
            record.history.insert(ScopeHistoryEntry(scope: scope, rounds: sorted), at: 0)
        }
        let totalCount = record.history.reduce(0) { $0 + $1.rounds.count }
        if totalCount > PhoneOutboxLimits.maxCachedRoundsTotal {
            var ranked: [(scopeIndex: Int, round: PhoneOutboxCachedRound)] = []
            ranked.reserveCapacity(totalCount)
            for (scopeIndex, entry) in record.history.enumerated() {
                for round in entry.rounds {
                    ranked.append((scopeIndex, round))
                }
            }
            ranked.sort { a, b in
                if a.round.atMs != b.round.atMs { return a.round.atMs > b.round.atMs }
                if a.round.id != b.round.id { return a.round.id > b.round.id }
                return a.scopeIndex < b.scopeIndex
            }
            var keptByScope: [Int: Set<String>] = [:]
            for item in ranked.prefix(PhoneOutboxLimits.maxCachedRoundsTotal) {
                keptByScope[item.scopeIndex, default: []].insert(item.round.id)
            }
            record.history = record.history.enumerated().compactMap { scopeIndex, entry in
                guard let kept = keptByScope[scopeIndex] else { return nil }
                let filtered = entry.rounds.filter { kept.contains($0.id) }
                return filtered.isEmpty ? nil : ScopeHistoryEntry(scope: entry.scope, rounds: filtered)
            }
        }
        try persist(record)
    }

    /// Restores cached text-only rounds for the given explicit scope.
    public func cachedRounds(for scope: PhoneOutboxScope) throws -> [PhoneOutboxCachedRound] {
        let record = try requireLoaded()
        return record.history.first(where: { $0.scope == scope })?.rounds ?? []
    }

    /// Purges all pending asks, cached history, and pairing state (used on remove/revoke/forget).
    /// Atomically closes this instance so no delayed callback or mutation can resurrect data,
    /// and writes a `pendingPurge` tombstone first so an interrupted erase completes on next `restore()`.
    public func purge() throws {
        let alreadyClosed = closed
        closed = true
        activeDispatch = nil
        if alreadyClosed {
            do {
                try store.erase()
            } catch {
                loadState = .failed(.purged)
                throw PhoneOutboxError.storageUnavailable
            }
            loadState = .failed(.purged)
            return
        }

        let nextEpoch: UInt64
        if case .loaded(let existing) = loadState {
            nextEpoch = existing.epoch &+ 1
        } else {
            nextEpoch = 2
        }

        var tombstone = Record.empty(epoch: nextEpoch)
        tombstone.pendingPurge = true
        do {
            let data = try JSONEncoder().encode(tombstone)
            try store.save(data)
        } catch {
            securityLockout = true
            loadState = .failed(.purged)
            throw PhoneOutboxError.writeFailed
        }

        do {
            try store.erase()
        } catch {
            loadState = .failed(.purged)
            throw PhoneOutboxError.storageUnavailable
        }
        loadState = .failed(.purged)
    }

    /// Explicitly approved re-pair: purges old pending asks and history even for the same pin.
    public func rePair(with grant: PhoneOutboxGrant) throws -> PhoneOutboxSnapshot {
        let record = try requireLoaded()
        let next = try applyRePair(grant: grant, previousEpoch: record.epoch)
        return makeSnapshot(next)
    }

    // MARK: - Helpers

    private func requireLoaded() throws -> Record {
        if closed {
            throw PhoneOutboxError.purged
        }
        switch loadState {
        case .loaded(let record):
            return record
        case .unloaded:
            throw PhoneOutboxError.storageUnavailable
        case .failed(let error):
            throw error
        }
    }

    private func persist(_ record: Record) throws {
        guard !closed else { throw PhoneOutboxError.purged }
        let data: Data
        do {
            data = try JSONEncoder().encode(record)
        } catch {
            throw PhoneOutboxError.writeFailed
        }
        do {
            try store.save(data)
        } catch {
            throw PhoneOutboxError.writeFailed
        }
        loadState = .loaded(record)
    }

    private func persistSecurityUpdate(_ record: Record) throws {
        do {
            try persist(record)
        } catch {
            activeDispatch = nil
            securityLockout = true
            loadState = .failed(closed ? .purged : .writeFailed)
            throw error
        }
    }

    private func validateDispatchGrant(_ verified: PhoneOutboxGrant, against record: inout Record) throws {
        guard let identity = record.identity else { throw PhoneOutboxError.notPaired }
        guard activeDispatch == nil else { throw PhoneOutboxError.dispatchInProgress }

        if identity != verified.identity {
            try applyIdentityChanged(&record)
            throw PhoneOutboxError.identityMismatch
        }

        let incomingPairing = verified.normalizedPairingID
        if let existingPairing = record.pairingID, existingPairing != incomingPairing {
            try applyIdentityChanged(&record)
            throw PhoneOutboxError.identityMismatch
        }

        guard !record.identityBlocked else {
            throw PhoneOutboxError.identityBlocked
        }
        if !verified.fullAccess {
            for idx in record.pending.indices {
                switch record.pending[idx].status {
                case .queued, .uncertain:
                    record.pending[idx].status = .refused(.revoked)
                case .refused:
                    break
                }
            }
            record.canQueueOffline = false
            record.epoch &+= 1
            try persistSecurityUpdate(record)
            throw PhoneOutboxError.offlineQueueUnsupported
        }
        guard verified.supportsOfflineQueue,
              let existingPairing = record.pairingID,
              incomingPairing == existingPairing
        else {
            throw PhoneOutboxError.offlineQueueUnsupported
        }
    }

    private func applyIdentityChanged(_ record: inout Record) throws {
        activeDispatch = nil
        record.epoch &+= 1
        record.canQueueOffline = false
        record.identityBlocked = true
        for idx in record.pending.indices {
            switch record.pending[idx].status {
            case .queued, .uncertain:
                record.pending[idx].status = .refused(.homeChanged)
            case .refused:
                break
            }
        }
        try persistSecurityUpdate(record)
    }

    private func applyRePair(grant: PhoneOutboxGrant, previousEpoch: UInt64) throws -> Record {
        activeDispatch = nil
        do {
            try store.erase()
        } catch {
            securityLockout = true
            loadState = .failed(.storageUnavailable)
            throw PhoneOutboxError.storageUnavailable
        }
        var fresh = Record.empty(epoch: previousEpoch &+ 1)
        fresh.identity = grant.identity
        fresh.pairingID = grant.normalizedPairingID
        fresh.canQueueOffline = grant.supportsOfflineQueue
        fresh.lastContactAtMs = grant.contactAtMs
        fresh.projects = grant.projects
        try persistSecurityUpdate(fresh)
        return fresh
    }

    func updateTrust(_ trust: DeviceTrust?, pairing: String) throws -> PhoneOutboxSnapshot {
        var record = try requireLoaded()
        guard record.pairingID == pairing, !record.identityBlocked else { throw PhoneOutboxError.identityMismatch }
        record.trust = trust
        try persist(record)
        return makeSnapshot(record)
    }

    func queueLoss(_ id: String, notify: Bool) throws -> PhoneOutboxSnapshot {
        var record = try requireLoaded()
        guard let trust = record.trust, record.lost == nil, record.canQueueOffline, !record.identityBlocked,
              trust.devices.contains(where: { $0.id == id }) else { throw PhoneOutboxError.invalidStateTransition }
        record.lost = LostDevice(key: UUID().uuidString, device: id, revision: trust.revision, notify: notify)
        try persist(record)
        return makeSnapshot(record)
    }

    func deliveredLoss(_ key: String) throws -> PhoneOutboxSnapshot {
        var record = try requireLoaded()
        guard record.lost?.key == key else { throw PhoneOutboxError.invalidStateTransition }
        record.lost = nil
        record.trust = nil
        try persist(record)
        return makeSnapshot(record)
    }

    private func makeSnapshot(_ record: Record) -> PhoneOutboxSnapshot {
        PhoneOutboxSnapshot(
            identity: record.identity,
            pairingID: record.pairingID,
            canQueueOffline: record.canQueueOffline,
            identityBlocked: record.identityBlocked,
            lastContactAtMs: record.lastContactAtMs,
            projects: record.projects,
            pending: record.pending,
            hasActiveDispatch: activeDispatch != nil,
            trust: record.trust,
            lost: record.lost
        )
    }
}
