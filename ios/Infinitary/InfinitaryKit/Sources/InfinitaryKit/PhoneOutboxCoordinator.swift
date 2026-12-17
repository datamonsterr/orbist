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
    @ObservationIgnored private var drainToken: UUID?
    @ObservationIgnored private var sessionEpoch: UInt64 = 0
    @ObservationIgnored private var grantSequence: UInt64 = 0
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
    private var drainToken: UUID?
    private var sessionEpoch: UInt64 = 0
    private var grantSequence: UInt64 = 0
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
    public private(set) var computerReturned = false

    public func readDevices() async {
        guard let session, session.canChange, let pairing = session.orbistPairingId else { return }
        let trust = try? await session.deviceTrust()
        guard session.canChange, pairing == session.orbistPairingId else { return }
        snapshot = try? await outbox.updateTrust(trust, pairing: pairing)
    }

    public func revokeLost(_ id: String, notify: Bool) async throws {
        snapshot = try await outbox.queueLoss(id, notify: notify)
        if let token = sessionIdentifier { startDrainIfNeeded(sessionToken: token, epoch: sessionEpoch) }
    }

    public func approveDevice(_ row: DeviceTrust.Row) async throws {
        guard let session, let trust = snapshot?.trust, let device = row.device, trust.challenges.contains(row),
              session.orbistPairingId == snapshot?.pairingID else { throw PhoneOutboxError.identityMismatch }
        try await session.manageDevice(device, challenge: row.id, key: UUID().uuidString, revision: trust.revision)
        await readDevices()
    }

    public func dismissReturn() { computerReturned = false }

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
        cancelDrain()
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
                guard !self.isPurged, self.sessionEpoch == epoch else { return }
                self.storageError = error
                self.isRestored = false
                self.offlineReason = .storageUnavailable
            } catch {
                guard !self.isPurged, self.sessionEpoch == epoch else { return }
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
        if let token = sessionIdentifier,
           canDispatch(sessionToken: token, epoch: sessionEpoch) != nil,
           next?.canQueueOffline == true,
           next?.identityBlocked == false {
            startDrainIfNeeded(sessionToken: token, epoch: sessionEpoch)
        }
        return ask
    }

    public func retryUncertain(askID: String, nowMs: Int64? = nil) async throws {
        guard !isPurged else { throw PhoneOutboxError.purged }
        let epoch = sessionEpoch
        guard let token = sessionIdentifier,
              let grant = canDispatch(sessionToken: token, epoch: epoch)
        else {
            throw PhoneOutboxError.offlineQueueUnsupported
        }
        let stamp = nowMs ?? Int64(Date().timeIntervalSince1970 * 1000)
        let dispatch = try await outbox.retryUncertain(askID: askID, verified: grant, nowMs: stamp)
        guard canDispatch(sessionToken: token, epoch: epoch) != nil else {
            await abortDispatch(dispatch)
            throw isPurged ? PhoneOutboxError.purged : PhoneOutboxError.offlineQueueUnsupported
        }
        let nextSnapshot = try? await outbox.snapshot()
        if !isPurged {
            snapshot = nextSnapshot
        }
        guard canDispatch(sessionToken: token, epoch: epoch) != nil else {
            await abortDispatch(dispatch)
            throw isPurged ? PhoneOutboxError.purged : PhoneOutboxError.offlineQueueUnsupported
        }
        let outcome = await performSend(dispatch: dispatch, sessionToken: token, epoch: epoch)
        if outcome == .abortedBeforeSend {
            throw isPurged ? PhoneOutboxError.purged : PhoneOutboxError.offlineQueueUnsupported
        }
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

    /// Synchronously fences all coordinator callbacks, cancels active drain tasks, and unbinds the session.
    public func beginPurge() {
        isPurged = true
        sessionEpoch &+= 1
        cancelDrain()
        boundGrant = nil
        onClearOfflineState?()
        unbind()
        snapshot = nil
        storageError = .purged
        offlineReason = .storageUnavailable
    }

    public func purge() async {
        beginPurge()
        try? await outbox.purge()
    }

    /// Purges the coordinator and propagates backing-store erase failures so callers can fail closed.
    public func purgeThrowing() async throws {
        beginPurge()
        try await outbox.purge()
    }

    // MARK: - Session Event Handlers

    public func handleVerifiedGrant(_ grant: PhoneOutboxGrant, boardFresh: Bool, sessionToken: ObjectIdentifier) async {
        guard !isPurged, isSessionBound, sessionIdentifier == sessionToken, grant.identity == identity else { return }
        grantSequence &+= 1
        let seq = grantSequence
        let epoch = sessionEpoch
        if !isRestored && storageError == nil {
            await restore()
        }
        guard !isPurged,
              isSessionBound,
              sessionIdentifier == sessionToken,
              self.sessionEpoch == epoch,
              self.grantSequence == seq,
              storageError == nil
        else { return }

        do {
            let next = try await outbox.recordVerifiedSession(grant)
            guard !isPurged,
                  isSessionBound,
                  sessionIdentifier == sessionToken,
                  self.sessionEpoch == epoch,
                  self.grantSequence == seq
            else { return }
            snapshot = next
            storageError = nil
            boundGrant = grant
            verifiedLiveProjectIDs = boardFresh ? Set(grant.projects.map(\.id)) : nil
            if !grant.fullAccess {
                cancelDrain()
            }
            updateOfflineReason(grant: grant, snapshot: next)
            if !next.identityBlocked, !next.projects.isEmpty, !hasLiveBoard() {
                onApplyOfflineProjects?(next.projects)
            }
            if boardFresh,
               canDispatch(sessionToken: sessionToken, epoch: epoch) != nil,
               next.canQueueOffline,
               !next.identityBlocked {
                startDrainIfNeeded(sessionToken: sessionToken, epoch: epoch)
            }
        } catch PhoneOutboxError.identityMismatch {
            guard !isPurged,
                  sessionIdentifier == sessionToken,
                  self.sessionEpoch == epoch,
                  self.grantSequence == seq
            else { return }
            let nextSnapshot = try? await outbox.snapshot()
            guard !isPurged,
                  sessionIdentifier == sessionToken,
                  self.sessionEpoch == epoch,
                  self.grantSequence == seq
            else { return }
            snapshot = nextSnapshot
            boundGrant = nil
            verifiedLiveProjectIDs = nil
            cancelDrain()
            onClearOfflineState?()
            offlineReason = .identityChanged
        } catch let error as PhoneOutboxError {
            guard !isPurged,
                  sessionIdentifier == sessionToken,
                  self.sessionEpoch == epoch,
                  self.grantSequence == seq
            else { return }
            storageError = error
            boundGrant = nil
            verifiedLiveProjectIDs = nil
            cancelDrain()
            offlineReason = .storageUnavailable
        } catch {
            guard !isPurged,
                  sessionIdentifier == sessionToken,
                  self.sessionEpoch == epoch,
                  self.grantSequence == seq
            else { return }
            storageError = .storageUnavailable
            boundGrant = nil
            verifiedLiveProjectIDs = nil
            cancelDrain()
            offlineReason = .storageUnavailable
        }
    }

    public func handleDisconnected(sessionToken: ObjectIdentifier) {
        guard sessionIdentifier == sessionToken else { return }
        sessionEpoch &+= 1
        cancelDrain()
        boundGrant = nil
        verifiedLiveProjectIDs = nil
    }

    public func handleIdentityChanged(sessionToken: ObjectIdentifier) async {
        guard !isPurged, sessionIdentifier == sessionToken else { return }
        sessionEpoch &+= 1
        let epoch = sessionEpoch
        cancelDrain()
        boundGrant = nil
        verifiedLiveProjectIDs = nil
        onClearOfflineState?()
        if let next = try? await outbox.markIdentityChanged() {
            guard !isPurged, sessionIdentifier == sessionToken, sessionEpoch == epoch else { return }
            snapshot = next
        }
        guard !isPurged, sessionIdentifier == sessionToken, sessionEpoch == epoch else { return }
        offlineReason = .identityChanged
    }

    private enum SendAttemptOutcome {
        case continueDrain
        case stopDrain
        case abortedBeforeSend
    }

    private func cancelDrain() {
        drainTask?.cancel()
        drainTask = nil
        drainToken = nil
        isDraining = false
    }

    private func canDispatch(sessionToken: ObjectIdentifier, epoch: UInt64) -> PhoneOutboxGrant? {
        guard !isPurged,
              isSessionBound,
              sessionIdentifier == sessionToken,
              sessionEpoch == epoch,
              isSessionInReach(),
              isSessionBoardFresh(),
              let grant = boundGrant,
              grant.fullAccess,
              grant.supportsOfflineQueue,
              grant.identity == identity,
              grant.normalizedPairingID == sessionPairingID()
        else {
            return nil
        }
        return grant
    }

    private func abortDispatch(_ dispatch: PhoneOutboxDispatch) async {
        try? await outbox.markTransportLost(dispatch: dispatch)
        if !isPurged {
            snapshot = try? await outbox.snapshot()
        }
    }

    private func startDrainIfNeeded(sessionToken: ObjectIdentifier, epoch: UInt64) {
        guard !isDraining, canDispatch(sessionToken: sessionToken, epoch: epoch) != nil else { return }
        guard snapshot?.lost != nil || pending.contains(where: { $0.status == .queued }) else { return }

        let token = UUID()
        drainToken = token
        isDraining = true
        drainTask = Task { @MainActor [weak self] in
            defer {
                if let self, self.drainToken == token {
                    self.isDraining = false
                    self.drainTask = nil
                    self.drainToken = nil
                }
            }
            var dispatchInProgressRetries = 0
            while let self,
                  !Task.isCancelled,
                  self.drainToken == token,
                  let grant = self.canDispatch(sessionToken: sessionToken, epoch: epoch) {
                let nowMs = Int64(Date().timeIntervalSince1970 * 1000)
                if let loss = self.snapshot?.lost {
                    #if canImport(Network)
                    guard let session = self.session else { return }
                    do {
                        try await session.manageDevice(loss.device, challenge: nil, key: loss.key, revision: loss.revision)
                        guard self.drainToken == token, session.orbistPairingId == grant.normalizedPairingID else { return }
                        self.snapshot = try await self.outbox.deliveredLoss(loss.key)
                        self.computerReturned = loss.notify
                        await self.readDevices()
                        continue
                    } catch { return }
                    #else
                    return
                    #endif
                }
                let dispatch: PhoneOutboxDispatch?
                do {
                    dispatch = try await self.outbox.beginNextSend(verified: grant, nowMs: nowMs)
                    dispatchInProgressRetries = 0
                } catch PhoneOutboxError.dispatchInProgress where dispatchInProgressRetries < 100 {
                    dispatchInProgressRetries += 1
                    try? await Task.sleep(for: .milliseconds(1))
                    continue
                } catch {
                    if !self.isPurged {
                        self.snapshot = try? await self.outbox.snapshot()
                    }
                    break
                }
                guard let dispatch else {
                    if !self.isPurged {
                        self.snapshot = try? await self.outbox.snapshot()
                    }
                    break
                }

                guard !Task.isCancelled,
                      self.drainToken == token,
                      self.canDispatch(sessionToken: sessionToken, epoch: epoch) != nil
                else {
                    await self.abortDispatch(dispatch)
                    break
                }
                let nextSnapshot = try? await self.outbox.snapshot()
                if !self.isPurged {
                    self.snapshot = nextSnapshot
                }
                guard !Task.isCancelled,
                      self.drainToken == token,
                      self.canDispatch(sessionToken: sessionToken, epoch: epoch) != nil
                else {
                    await self.abortDispatch(dispatch)
                    break
                }

                let outcome = await self.performSend(dispatch: dispatch, sessionToken: sessionToken, epoch: epoch)
                if outcome != .continueDrain { break }
            }
        }
    }

    @discardableResult
    private func performSend(dispatch: PhoneOutboxDispatch, sessionToken: ObjectIdentifier, epoch: UInt64) async -> SendAttemptOutcome {
        guard canDispatch(sessionToken: sessionToken, epoch: epoch) != nil,
              let sendAsk else {
            await abortDispatch(dispatch)
            return .abortedBeforeSend
        }
        do {
            let answer = try await sendAsk(dispatch.text, dispatch.scope.wireFocusedProjectId, dispatch.key)
            if !isPurged {
                if answer.ok {
                    try? await outbox.confirmSent(dispatch: dispatch)
                } else {
                    let reason = Self.refusalReason(from: answer.text)
                    try? await outbox.failSend(dispatch: dispatch, reason: reason)
                }
            }
            guard !isPurged else { return .stopDrain }
            snapshot = try? await outbox.snapshot()
            guard canDispatch(sessionToken: sessionToken, epoch: epoch) != nil else { return .stopDrain }
            if answer.ok {
                onRefreshAfterDelivery?()
            }
            return .continueDrain
        } catch PhoneError.refused(let message) {
            if !isPurged {
                let reason = Self.refusalReason(from: message)
                try? await outbox.failSend(dispatch: dispatch, reason: reason)
            }
            guard !isPurged else { return .stopDrain }
            snapshot = try? await outbox.snapshot()
            return canDispatch(sessionToken: sessionToken, epoch: epoch) != nil ? .continueDrain : .stopDrain
        } catch {
            if !isPurged {
                try? await outbox.markTransportLost(dispatch: dispatch)
            }
            guard !isPurged else { return .stopDrain }
            snapshot = try? await outbox.snapshot()
            return canDispatch(sessionToken: sessionToken, epoch: epoch) != nil ? .continueDrain : .stopDrain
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
