import Foundation

/// Identifies an isolated composer draft by paired home and project scope (`nil` = All projects / Global).
public struct PhoneComposerDraftKey: Hashable, Sendable {
    public let homeId: String
    public let projectId: String?

    public init(homeId: String, projectId: String?) {
        self.homeId = homeId
        self.projectId = projectId
    }
}

/// Per-(home, project) draft state kept in memory across focus changes, tabs, and rotations.
public struct PhoneComposerDraft<Photo: Sendable>: Sendable {
    public var text: String = ""
    public var photos: [Photo] = []
    public var replacing: String?
    public var problem: String?
    public var loadingCount: Int = 0
    public var queueingCount: Int = 0

    public var isLoading: Bool { loadingCount > 0 }
    public var isQueueing: Bool { queueingCount > 0 }

    public init() {}
}

/// Single owner of per-(home, project) composer drafts with generation guards for async sends and photo decodes.
public struct PhoneComposerDrafts<Photo: Sendable>: Sendable {
    public struct PendingSend: Sendable {
        public let key: PhoneComposerDraftKey
        public let text: String
        public let photos: [Photo]
        public let replacing: String?
        fileprivate let homeGeneration: Int
    }

    public struct PhotoLoadTicket: Sendable {
        public let key: PhoneComposerDraftKey
        fileprivate let homeGeneration: Int
    }

    public struct QueueTicket: Sendable {
        public let key: PhoneComposerDraftKey
        public let expectedText: String
        fileprivate let homeGeneration: Int
    }

    private var drafts: [PhoneComposerDraftKey: PhoneComposerDraft<Photo>] = [:]
    private var homeGenerations: [String: Int] = [:]

    public init() {}

    public func draft(for key: PhoneComposerDraftKey) -> PhoneComposerDraft<Photo> {
        drafts[key] ?? PhoneComposerDraft<Photo>()
    }

    public mutating func setText(_ text: String, for key: PhoneComposerDraftKey) {
        var entry = drafts[key] ?? PhoneComposerDraft<Photo>()
        entry.text = text
        if entry.text.isEmpty && entry.photos.isEmpty { entry.replacing = nil }
        drafts[key] = entry
    }

    public mutating func setPhotos(_ photos: [Photo], for key: PhoneComposerDraftKey) {
        var entry = drafts[key] ?? PhoneComposerDraft<Photo>()
        entry.photos = photos
        if entry.text.isEmpty && entry.photos.isEmpty { entry.replacing = nil }
        drafts[key] = entry
    }

    public mutating func setReplacing(_ replacing: String?, for key: PhoneComposerDraftKey) {
        var entry = drafts[key] ?? PhoneComposerDraft<Photo>()
        entry.replacing = replacing
        drafts[key] = entry
    }

    public mutating func setProblem(_ problem: String?, for key: PhoneComposerDraftKey) {
        var entry = drafts[key] ?? PhoneComposerDraft<Photo>()
        entry.problem = problem
        drafts[key] = entry
    }

    public mutating func beginSend(for key: PhoneComposerDraftKey) -> PendingSend? {
        let entry = drafts[key] ?? PhoneComposerDraft<Photo>()
        return beginSend(for: key, validatedReplaces: entry.replacing)
    }

    public mutating func beginSend(for key: PhoneComposerDraftKey, validatedReplaces: String?) -> PendingSend? {
        let entry = drafts[key] ?? PhoneComposerDraft<Photo>()
        guard !entry.text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty || !entry.photos.isEmpty else {
            return nil
        }
        let pending = PendingSend(
            key: key,
            text: entry.text,
            photos: entry.photos,
            replacing: validatedReplaces,
            homeGeneration: generation(for: key.homeId)
        )
        var cleared = entry
        cleared.text = ""
        cleared.photos = []
        cleared.replacing = nil
        cleared.problem = nil
        drafts[key] = cleared
        return pending
    }

    public mutating func restoreSend(_ pending: PendingSend, mergePhotos: ([Photo], [Photo]) -> [Photo]) {
        guard pending.homeGeneration == generation(for: pending.key.homeId) else { return }
        var entry = drafts[pending.key] ?? PhoneComposerDraft<Photo>()
        entry.text = entry.text.isEmpty ? pending.text : pending.text + "\n" + entry.text
        entry.photos = mergePhotos(pending.photos, entry.photos)
        drafts[pending.key] = entry
    }

    public mutating func beginPhotoLoad(for key: PhoneComposerDraftKey) -> PhotoLoadTicket {
        var entry = drafts[key] ?? PhoneComposerDraft<Photo>()
        entry.loadingCount += 1
        entry.problem = nil
        drafts[key] = entry
        return PhotoLoadTicket(key: key, homeGeneration: generation(for: key.homeId))
    }

    public func isValid(_ ticket: PhotoLoadTicket) -> Bool {
        ticket.homeGeneration == generation(for: ticket.key.homeId)
    }

    public func photos(for ticket: PhotoLoadTicket) -> [Photo] {
        guard isValid(ticket) else { return [] }
        return drafts[ticket.key]?.photos ?? []
    }

    public mutating func updatePhotos(for ticket: PhotoLoadTicket, _ photos: [Photo]) {
        guard isValid(ticket) else { return }
        var entry = drafts[ticket.key] ?? PhoneComposerDraft<Photo>()
        entry.photos = photos
        drafts[ticket.key] = entry
    }

    public mutating func finishPhotoLoad(_ ticket: PhotoLoadTicket, photos: [Photo]? = nil, problem: String?) {
        guard isValid(ticket) else { return }
        var entry = drafts[ticket.key] ?? PhoneComposerDraft<Photo>()
        entry.loadingCount = max(0, entry.loadingCount - 1)
        if let photos, !photos.isEmpty {
            entry.photos.append(contentsOf: photos)
        }
        if let problem {
            entry.problem = problem
        }
        drafts[ticket.key] = entry
    }

    public mutating func beginQueue(for key: PhoneComposerDraftKey) -> QueueTicket? {
        var entry = drafts[key] ?? PhoneComposerDraft<Photo>()
        guard !entry.isQueueing, !entry.isLoading else { return nil }
        guard !entry.text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else { return nil }
        entry.queueingCount += 1
        entry.problem = nil
        drafts[key] = entry
        return QueueTicket(key: key, expectedText: entry.text, homeGeneration: generation(for: key.homeId))
    }

    public func isValid(_ ticket: QueueTicket) -> Bool {
        ticket.homeGeneration == generation(for: ticket.key.homeId)
    }

    @discardableResult
    public mutating func finishQueue(_ ticket: QueueTicket, succeeded: Bool, problem: String? = nil) -> Bool {
        guard isValid(ticket) else { return false }
        var entry = drafts[ticket.key] ?? PhoneComposerDraft<Photo>()
        entry.queueingCount = max(0, entry.queueingCount - 1)
        if succeeded {
            if entry.text == ticket.expectedText {
                entry.text = ""
            }
            entry.problem = nil
        } else if let problem {
            entry.problem = problem
        }
        drafts[ticket.key] = entry
        return true
    }

    public func allowsSend(for key: PhoneComposerDraftKey, canMessage: Bool, canChange: Bool) -> Bool {
        let entry = draft(for: key)
        let hasContent = !entry.text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty || !entry.photos.isEmpty
        return canMessage
            && !entry.isLoading
            && !entry.isQueueing
            && hasContent
            && (canChange || entry.photos.isEmpty)
            && Self.allowsSend(canChange: canChange, projectId: key.projectId)
    }

    public func allowsQueue(for key: PhoneComposerDraftKey, showQueueButton: Bool, replaces: String?) -> Bool {
        let entry = draft(for: key)
        return showQueueButton
            && !entry.isQueueing
            && !entry.isLoading
            && replaces == nil
            && !entry.text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
    }

    public mutating func recoverText(_ text: String, to key: PhoneComposerDraftKey) {
        var entry = drafts[key] ?? PhoneComposerDraft<Photo>()
        if entry.text.isEmpty {
            entry.text = text
        } else if !("\n" + entry.text + "\n").contains("\n" + text + "\n") {
            entry.text = entry.text + "\n" + text
        }
        drafts[key] = entry
    }

    public mutating func purgeHome(_ homeId: String) {
        homeGenerations[homeId, default: 0] += 1
        drafts = drafts.filter { $0.key.homeId != homeId }
    }

    public mutating func purgeAll() {
        for homeId in Set(drafts.keys.map(\.homeId)).union(homeGenerations.keys) {
            homeGenerations[homeId, default: 0] += 1
        }
        drafts.removeAll()
    }

    private func generation(for homeId: String) -> Int {
        homeGenerations[homeId, default: 0]
    }

    /// A read-only host cannot accept a scoped payload; never degrade a scoped send into raw unscoped Global text.
    public static func allowsSend(canChange: Bool, projectId: String?) -> Bool {
        canChange || projectId == nil
    }

    /// Builds `inf:converse` payload using `"images"` (never `"pictures"`), omitting `focusedProjectId` when nil,
    /// and never allowing stale context fields to overwrite the captured focus.
    public static func conversePayload(
        text: String,
        images: [[String: Any]],
        focusedProjectId: String?,
        replaces: String?,
        extraFields: [String: String]
    ) -> [String: Any] {
        var payload: [String: Any] = ["text": text, "images": images]
        for (key, value) in extraFields where key != "focusedProjectId" {
            payload[key] = value
        }
        if let focusedProjectId, !focusedProjectId.isEmpty {
            payload["focusedProjectId"] = focusedProjectId
        }
        if let replaces, !replaces.isEmpty {
            payload["replaces"] = replaces
        }
        return payload
    }
}
