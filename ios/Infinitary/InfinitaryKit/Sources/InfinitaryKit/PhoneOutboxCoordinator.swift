import Foundation
#if canImport(Observation) && !os(Linux)
import Observation
#endif

/// Explains why offline queueing is unavailable when the phone is out of reach.
public enum PhoneOutboxOfflineReason: Equatable, Sendable {
    case notVerified
    case readOnly
    case unsupportedHost
    case identityChanged
    case storageUnavailable
}

/// Coordinates a single paired `(hostPin, phonePin)` `PhoneOutbox` with session lifecycle,
/// encrypted offline history/project restoration, and FIFO keyed-ask draining.
#if canImport(Observation) && !os(Linux)
@MainActor @Observable
#else
@MainActor
#endif
public final class PhoneOutboxSessionCoordinator {
    public typealias SendAskHandler = @MainActor (_ text: String, _ focusedProjectId: String?, _ key: String) async throws -> PhoneAnswer

    public let identity: PhoneOutboxIdentity
    private let outbox: PhoneOutbox

    #if canImport(Observation) && !os(Linux)
    @ObservationIgnored private var drainTask: Task<Void, Never>?
    @ObservationIgnored private var sessionEpoch: UInt64 = 0
    @ObservationIgnored private var boundGrant: PhoneOutboxGrant?
    @ObservationIgnored private var restoreTask: Task<Void, Never>?

    #if canImport(Network)
    @ObservationIgnored private weak var session: ReadOnlySession?
    #endif

    @ObservationIgnored private var verifiedLiveProjectIDs: Set<String>?
    @ObservationIgnored private var isSessionBound = false
    @ObservationIgnored private var sessionIdentifier: ObjectIdentifier?
    @ObservationIgnored private var isSessionInReach: @MainActor () -> Bool = { false }
    @ObservationIgnored private var isSessionBoardFresh: @MainActor () -> Bool = { false }
    @ObservationIgnored private var sessionPairingID: @MainActor () -> String? = { nil }
    @ObservationIgnored private var hasLiveBoard: @MainActor () -> Bool = { false }
    @ObservationIgnored private var sendAsk: SendAskHandler?
    @ObservationIgnored private var onRefreshAfterDelivery: (@MainActor () -> Void)?
    @ObservationIgnored private var onApplyOfflineProjects: (@MainActor ([PhoneOutboxProject]) -> Void)?
    @ObservationIgnored private var onClearOfflineState: (@MainActor () -> Void)?
    #else
    private var drainTask: Task<Void, Never>?
    private var sessionEpoch: UInt64 = 0
    private var boundGrant: PhoneOutboxGrant?
    private var restoreTask: Task<Void, Never>?
    private var verifiedLiveProjectIDs: Set<String>?
    private var isSessionBound = false
    private var sessionIdentifier: ObjectIdentifier?
    private var isSessionInReach: @MainActor () -> Bool = { false }
    private var isSessionBoardFresh: @MainActor () -> Bool = { false }
    private var sessionPairingID: @MainActor () -> String? = { nil }
    private var hasLiveBoard: @MainActor () -> Bool = { false }
    private var sendAsk: SendAskHandler?
    private var onRefreshAfterDelivery: (@MainActor () -> Void)?
    private var onApplyOfflineProjects: (@MainActor ([PhoneOutboxProject]) -> Void)?
    private var onClearOfflineState: (@MainActor () -> Void)?
    #endif

    public private(set) var snapshot: PhoneOutboxSnapshot?
    public private(set) var storageError: PhoneOutboxError?
    public private(set) var isRestored = false
    public private(set) var isPurged = false
    public private(set) var isDraining = false
    public private(set) var offlineReason: PhoneOutboxOfflineReason? = .notVerified

    public init(identity: PhoneOutboxIdentity, outbox: PhoneOutbox) {
        self.identity = identity
        self.outbox = outbox
    }

    public struct ResolvedDraftRecovery: Equatable, Sendable {
        public let text: String
        public let originalScope: PhoneOutboxScope
        public let targetProjectID: String?
        public let redirectedToAllProjects: Bool
    }

    public var pending: [PhoneOutboxAsk] {
        snapshot?.pending ?? []
    }

    public func pendingCount(for focus: String?) -> Int {
        pending.filter { $0.scope.matches(filterFocus: focus) }.count
    }

    public func isProjectVerifiedMissing(for ask: PhoneOutboxAsk) -> Bool {
        guard case .project(let id) = ask.scope else { return false }
        if ask.status == .refused(.projectVanished) {
            return true
        }
        guard !isPurged,
              isSessionBound,
              isSessionInReach(),
              isSessionBoardFresh(),
              hasLiveBoard(),
              let verifiedLiveProjectIDs else {
            return false
        }
        return !verifiedLiveProjectIDs.contains(id)
    }

    public var canQueueOffline: Bool {
        !isPurged
            && storageError == nil
            && snapshot?.canQueueOffline == true
            && snapshot?.identityBlocked == false
    }

    #if canImport(Network)
    public func bind(session: ReadOnlySession) {
        guard !isPurged else { return }
        if self.session !== session {
            unbind()
            self.session = session
            self.isSessionBound = true
            self.sessionIdentifier = ObjectIdentifier(session)
        }
        isSessionInReach = { [weak session] in session?.contact == "in-reach" }
        isSessionBoardFresh = { [weak session] in session?.boardFreshOnSocket == true }
        sessionPairingID = { [weak session] in session?.orbistPairingId }
        hasLiveBoard = { [weak session] in session?.board != nil }
        sendAsk = { [weak session] text, focusedProjectId, key in
            guard let session else { throw PhoneError.unconfirmed }
            return try await session.sendKeyedAsk(text: text, focusedProjectId: focusedProjectId, key: key)
        }
        onRefreshAfterDelivery = { [weak session] in
            session?.refreshAfterQueuedDelivery()
        }
        onApplyOfflineProjects = { [weak session] projects in
            session?.setOfflineCachedProjects(projects)
        }
        onClearOfflineState = { [weak session] in
            session?.clearOfflineCachedProjects()
            session?.clearConversationCache()
        }

        let token = ObjectIdentifier(session)
        session.onOutboxGrant = { [weak self] grant, boardFresh in
            guard let self else { return }
            Task { @MainActor [weak self] in
                await self?.handleVerifiedGrant(grant, boardFresh: boardFresh, sessionToken: token)
            }
        }
        session.onOutboxDisconnected = { [weak self] in
            self?.handleDisconnected(sessionToken: token)
        }
        session.onOutboxIdentityChanged = { [weak self] in
            guard let self else { return }
            Task { @MainActor [weak self] in
                await self?.handleIdentityChanged(sessionToken: token)
            }
        }
        if let snapshot, !snapshot.identityBlocked, !snapshot.projects.isEmpty, session.board == nil {
            session.setOfflineCachedProjects(snapshot.projects)
        }
    }
    #endif

    /// Binds portable session callbacks for non-Network unit tests and orchestration checks.
    public func bindTransport(
        token: ObjectIdentifier,
        inReach: @escaping @MainActor () -> Bool,
        boardFresh: @escaping @MainActor () -> Bool,
        pairingID: @escaping @MainActor () -> String?,
        hasBoard: @escaping @MainActor () -> Bool = { false },
        sendAsk: @escaping SendAskHandler,
        refreshAfterDelivery: @escaping @MainActor () -> Void = {},
        applyOfflineProjects: @escaping @MainActor ([PhoneOutboxProject]) -> Void = { _ in },
        clearOfflineState: @escaping @MainActor () -> Void = {}
    ) {
        guard !isPurged else { return }
        if sessionIdentifier != token {
            unbind()
            isSessionBound = true
            sessionIdentifier = token
        }
        isSessionInReach = inReach
        isSessionBoardFresh = boardFresh
        sessionPairingID = pairingID
        hasLiveBoard = hasBoard
        self.sendAsk = sendAsk
        onRefreshAfterDelivery = refreshAfterDelivery
        onApplyOfflineProjects = applyOfflineProjects
        onClearOfflineState = clearOfflineState
        if let snapshot, !snapshot.identityBlocked, !snapshot.projects.isEmpty, !hasBoard() {
            applyOfflineProjects(snapshot.projects)
        }
    }

    public func unbind() {
        sessionEpoch &+= 1
        drainTask?.cancel()
        drainTask = nil
        isDraining = false
        boundGrant = nil
        verifiedLiveProjectIDs = nil
        isSessionBound = false
        sessionIdentifier = nil
        isSessionInReach = { false }
        isSessionBoardFresh = { false }
        sessionPairingID = { nil }
        hasLiveBoard = { false }
        sendAsk = nil
        onRefreshAfterDelivery = nil
        onApplyOfflineProjects = nil
        onClearOfflineState = nil
        #if canImport(Network)
        if let session {
            session.onOutboxGrant = nil
            session.onOutboxDisconnected = nil
            session.onOutboxIdentityChanged = nil
        }
        session = nil
        #endif
    }

    public func restore() async {
        guard !isPurged else { return }
        if let restoreTask {
            await restoreTask.value
            return
        }
        let epoch = sessionEpoch
        let task = Task { @MainActor [weak self] in
            guard let self, !self.isPurged else { return }
            do {
                let snap = try await self.outbox.restore()
                guard !self.isPurged, self.sessionEpoch == epoch else { return }
                self.snapshot = snap
                self.storageError = nil
                self.isRestored = true
                self.updateOfflineReason(grant: self.boundGrant, snapshot: snap)
                if !snap.identityBlocked, !snap.projects.isEmpty, !self.hasLiveBoard() {
                    self.onApplyOfflineProjects?(snap.projects)
                }
            } catch let error as PhoneOutboxError {
                guard !self.isPurged else { return }
                self.storageError = error
                self.isRestored = false
                self.offlineReason = .storageUnavailable
            } catch {
                guard !self.isPurged else { return }
                self.storageError = .storageUnavailable
                self.isRestored = false
                self.offlineReason = .storageUnavailable
            }
        }
        restoreTask = task
        await task.value
        restoreTask = nil
    }

    public func enqueue(text: String, scope: PhoneOutboxScope, nowMs: Int64? = nil) async throws -> PhoneOutboxAsk {
        guard !isPurged else { throw PhoneOutboxError.purged }
        if !isRestored && storageError == nil {
            await restore()
        }
        guard !isPurged else { throw PhoneOutboxError.purged }
        if let storageError { throw storageError }
        let stamp = nowMs ?? Int64(Date().timeIntervalSince1970 * 1000)
        let ask = try await outbox.enqueue(text: text, scope: scope, nowMs: stamp)
        guard !isPurged else { throw PhoneOutboxError.purged }
        let next = try? await outbox.snapshot()
        guard !isPurged else { throw PhoneOutboxError.purged }
        snapshot = next
        return ask
    }

    public func retryUncertain(askID: String, nowMs: Int64? = nil) async throws {
        guard !isPurged else { throw PhoneOutboxError.purged }
        guard isSessionBound,
              let token = sessionIdentifier,
              isSessionInReach(),
              isSessionBoardFresh(),
              let grant = boundGrant,
              grant.supportsOfflineQueue,
              grant.identity == identity,
              grant.normalizedPairingID == sessionPairingID()
        else {
            throw PhoneOutboxError.offlineQueueUnsupported
        }
        let epoch = sessionEpoch
        let stamp = nowMs ?? Int64(Date().timeIntervalSince1970 * 1000)
        let dispatch = try await outbox.retryUncertain(askID: askID, verified: grant, nowMs: stamp)
        guard !isPurged, isSessionBound, sessionIdentifier == token, sessionEpoch == epoch else {
            throw PhoneOutboxError.purged
        }
        snapshot = try? await outbox.snapshot()
        await performSend(dispatch: dispatch, sessionToken: token, epoch: epoch)
    }

    public func recoverTextToDraft(askID: String) async throws -> PhoneOutboxDraftRecovery {
        guard !isPurged else { throw PhoneOutboxError.purged }
        let recovery = try await outbox.recoverTextToDraft(askID: askID)
        guard !isPurged else { throw PhoneOutboxError.purged }
        return recovery
    }

    public func recoverRefusedAskToDraft(askID: String) async throws -> ResolvedDraftRecovery {
        guard !isPurged else { throw PhoneOutboxError.purged }
        let ask = pending.first(where: { $0.id == askID })
        let recovery = try await outbox.recoverTextToDraft(askID: askID)
        guard !isPurged else { throw PhoneOutboxError.purged }
        let redirected = ask.map { isProjectVerifiedMissing(for: $0) } ?? false
        let targetProjectID: String? = switch recovery.scope {
        case .allProjects: nil
        case .global: "global"
        case .project(let id): redirected ? nil : id
        }
        return ResolvedDraftRecovery(
            text: recovery.text,
            originalScope: recovery.scope,
            targetProjectID: targetProjectID,
            redirectedToAllProjects: redirected
        )
    }

    public func discard(askID: String) async throws {
        guard !isPurged else { throw PhoneOutboxError.purged }
        try await outbox.discard(askID: askID)
        guard !isPurged else { throw PhoneOutboxError.purged }
        let next = try? await outbox.snapshot()
        guard !isPurged else { return }
        snapshot = next
    }

    public func cacheConversationRounds(_ rounds: [PhoneConversationRound], for scope: String?) async {
        guard !isPurged, snapshot?.identity != nil, snapshot?.identityBlocked != true else { return }
        let safe = PhoneConversation.safeCachedRounds(from: rounds)
        guard !safe.isEmpty else { return }
        try? await outbox.cacheRounds(safe, for: PhoneOutboxScope.focused(scope))
    }

    public func loadCachedConversationRounds(for scope: String?) async -> [PhoneConversationRound] {
        guard !isPurged else { return [] }
        if !isRestored && storageError == nil {
            await restore()
        }
        guard !isPurged, snapshot?.identity != nil, snapshot?.identityBlocked != true else { return [] }
        let cached = (try? await outbox.cachedRounds(for: PhoneOutboxScope.focused(scope))) ?? []
        return cached.map(PhoneConversationRound.init(cached:))
    }

    public func purge() async {
        isPurged = true
        sessionEpoch &+= 1
        drainTask?.cancel()
        drainTask = nil
        isDraining = false
        boundGrant = nil
        onClearOfflineState?()
        unbind()
        try? await outbox.purge()
        snapshot = nil
        storageError = .purged
        offlineReason = .storageUnavailable
    }

    // MARK: - Session Event Handlers

    public func handleVerifiedGrant(_ grant: PhoneOutboxGrant, boardFresh: Bool, sessionToken: ObjectIdentifier) async {
        guard !isPurged, isSessionBound, sessionIdentifier == sessionToken, grant.identity == identity else { return }
        if !isRestored && storageError == nil {
            await restore()
        }
        guard !isPurged, isSessionBound, sessionIdentifier == sessionToken, storageError == nil else { return }

        let epoch = sessionEpoch
        do {
            let next = try await outbox.recordVerifiedSession(grant)
            guard !isPurged, isSessionBound, sessionIdentifier == sessionToken, self.sessionEpoch == epoch else { return }
            snapshot = next
            storageError = nil
            boundGrant = grant
            verifiedLiveProjectIDs = boardFresh ? Set(grant.projects.map(\.id)) : nil
            updateOfflineReason(grant: grant, snapshot: next)
            if !next.identityBlocked, !next.projects.isEmpty, !hasLiveBoard() {
                onApplyOfflineProjects?(next.projects)
            }
            if boardFresh,
               isSessionInReach(),
               isSessionBoardFresh(),
               next.canQueueOffline,
               !next.identityBlocked {
                startDrainIfNeeded(sessionToken: sessionToken, epoch: epoch)
            }
        } catch PhoneOutboxError.identityMismatch {
            guard !isPurged, sessionIdentifier == sessionToken else { return }
            snapshot = try? await outbox.snapshot()
            boundGrant = nil
            drainTask?.cancel()
            drainTask = nil
            isDraining = false
            onClearOfflineState?()
            offlineReason = .identityChanged
        } catch let error as PhoneOutboxError {
            guard !isPurged, sessionIdentifier == sessionToken else { return }
            storageError = error
            boundGrant = nil
            offlineReason = .storageUnavailable
        } catch {
            guard !isPurged, sessionIdentifier == sessionToken else { return }
            storageError = .storageUnavailable
            boundGrant = nil
            offlineReason = .storageUnavailable
        }
    }

    public func handleDisconnected(sessionToken: ObjectIdentifier) {
        guard sessionIdentifier == sessionToken else { return }
        sessionEpoch &+= 1
        drainTask?.cancel()
        drainTask = nil
        isDraining = false
        boundGrant = nil
        verifiedLiveProjectIDs = nil
    }

    public func handleIdentityChanged(sessionToken: ObjectIdentifier) async {
        guard !isPurged, sessionIdentifier == sessionToken else { return }
        sessionEpoch &+= 1
        drainTask?.cancel()
        drainTask = nil
        isDraining = false
        boundGrant = nil
        verifiedLiveProjectIDs = nil
        onClearOfflineState?()
        if let next = try? await outbox.markIdentityChanged() {
            guard !isPurged, sessionIdentifier == sessionToken else { return }
            snapshot = next
        }
        guard !isPurged, sessionIdentifier == sessionToken else { return }
        offlineReason = .identityChanged
    }

    private func startDrainIfNeeded(sessionToken: ObjectIdentifier, epoch: UInt64) {
        guard !isDraining, !isPurged, isSessionBound, sessionIdentifier == sessionToken, sessionEpoch == epoch else { return }
        guard pending.contains(where: { $0.status == .queued }) else { return }

        isDraining = true
        drainTask = Task { @MainActor [weak self] in
            defer {
                if let self {
                    self.isDraining = false
                    self.drainTask = nil
                }
            }
            while let self,
                  !Task.isCancelled,
                  !self.isPurged,
                  self.isSessionBound,
                  self.sessionIdentifier == sessionToken,
                  self.sessionEpoch == epoch,
                  self.isSessionInReach(),
                  self.isSessionBoardFresh(),
                  let grant = self.boundGrant,
                  grant.supportsOfflineQueue,
                  grant.identity == self.identity,
                  grant.normalizedPairingID == self.sessionPairingID() {
                let nowMs = Int64(Date().timeIntervalSince1970 * 1000)
                let dispatch: PhoneOutboxDispatch?
                do {
                    dispatch = try await self.outbox.beginNextSend(verified: grant, nowMs: nowMs)
                } catch {
                    self.snapshot = try? await self.outbox.snapshot()
                    break
                }
                self.snapshot = try? await self.outbox.snapshot()
                guard let dispatch else { break }

                let keepGoing = await self.performSend(dispatch: dispatch, sessionToken: sessionToken, epoch: epoch)
                if !keepGoing { break }
            }
        }
    }

    @discardableResult
    private func performSend(dispatch: PhoneOutboxDispatch, sessionToken: ObjectIdentifier, epoch: UInt64) async -> Bool {
        guard let sendAsk else { return false }
        do {
            let answer = try await sendAsk(dispatch.text, dispatch.scope.wireFocusedProjectId, dispatch.key)
            guard !isPurged, isSessionBound, sessionIdentifier == sessionToken, sessionEpoch == epoch else { return false }
            if answer.ok {
                try? await outbox.confirmSent(dispatch: dispatch)
                guard !isPurged, isSessionBound, sessionIdentifier == sessionToken, sessionEpoch == epoch else { return false }
                snapshot = try? await outbox.snapshot()
                guard !isPurged else { return false }
                onRefreshAfterDelivery?()
                return true
            } else {
                let reason = Self.refusalReason(from: answer.text)
                try? await outbox.failSend(dispatch: dispatch, reason: reason)
                guard !isPurged, isSessionBound, sessionIdentifier == sessionToken, sessionEpoch == epoch else { return false }
                snapshot = try? await outbox.snapshot()
                return true
            }
        } catch PhoneError.refused(let message) {
            guard !isPurged, isSessionBound, sessionIdentifier == sessionToken, sessionEpoch == epoch else { return false }
            let reason = Self.refusalReason(from: message)
            try? await outbox.failSend(dispatch: dispatch, reason: reason)
            guard !isPurged, isSessionBound, sessionIdentifier == sessionToken, sessionEpoch == epoch else { return false }
            snapshot = try? await outbox.snapshot()
            return true
        } catch {
            guard !isPurged else { return false }
            try? await outbox.markTransportLost(dispatch: dispatch)
            guard !isPurged else { return false }
            snapshot = try? await outbox.snapshot()
            return isSessionInReach() && isSessionBoardFresh() && sessionIdentifier == sessionToken && sessionEpoch == epoch
        }
    }

    private func updateOfflineReason(grant: PhoneOutboxGrant?, snapshot: PhoneOutboxSnapshot) {
        if snapshot.identityBlocked {
            offlineReason = .identityChanged
        } else if let grant {
            if !grant.fullAccess {
                offlineReason = .readOnly
            } else if !grant.supportsOfflineQueue {
                offlineReason = .unsupportedHost
            } else {
                offlineReason = nil
            }
        } else if snapshot.identity == nil {
            offlineReason = .notVerified
        } else if snapshot.canQueueOffline {
            offlineReason = nil
        } else {
            offlineReason = .unsupportedHost
        }
    }

    private static func refusalReason(from raw: String?) -> PhoneOutboxRefusalReason {
        let trimmed = raw?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
        let lower = trimmed.lowercased()
        if lower == "expired" { return .expired }
        if lower == "revoked" { return .revoked }
        if lower == "superseded" { return .superseded }
        if lower == "invalid" { return .invalid }
        if lower == "project_vanished" || lower == "projectvanished" { return .projectVanished }
        return PhoneOutboxRefusalReason.sanitizedCode(trimmed.isEmpty ? "rejected" : trimmed)
    }
}
