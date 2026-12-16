import Foundation

/// Pure presentation and selection rules for the Filter sheet's Project and Paired home sections.
public enum PhoneHomeFilter {
    public static let currentHomeRowId = "filter-home-current"
    public static let otherHomeRowPrefix = "filter-home-other-"

    public struct ReachLabels: Equatable, Sendable {
        public let answers: String
        public let notAnswering: String
        public let looking: String

        public init(answers: String, notAnswering: String, looking: String) {
            self.answers = answers
            self.notAnswering = notAnswering
            self.looking = looking
        }
    }

    public struct HomeRow: Equatable, Sendable, Identifiable {
        public let id: String
        public let pin: String?
        public let title: String
        public let line: String
        public let isCurrent: Bool
    }

    public static func word(_ key: String, fallback: String) -> String {
        Bundle.module.localizedString(forKey: key, value: fallback, table: "HomeFilter")
    }

    public static var pairedHomeSectionTitle: String {
        word("phoneFilterPairedHome", fallback: "Paired home")
    }

    /// Filter is offered when project switching is available or when other real kept computers exist.
    public static func isOffered(projectFilterShown: Bool, isSample: Bool, otherKeptCount: Int) -> Bool {
        projectFilterShown || (!isSample && otherKeptCount > 0)
    }

    /// Appends Global ask destination hint only for coordinator workspace hosts (not legacy or sample).
    public static func allProjectsLine(counts: String, supportsWorkspace: Bool, isSample: Bool) -> String {
        guard supportsWorkspace, !isSample else { return counts }
        return "\(counts) · \(word("phoneFilterAsksGoToGlobal", fallback: "Asks go to Global"))"
    }

    /// Connection and known capabilities for the currently shown home; never infers capabilities before welcome.
    public static func currentHomeLine(
        reachLine: String,
        isSample: Bool,
        inReach: Bool,
        supportsWorkspace: Bool,
        supportsKeyedAsks: Bool,
        fullAccess: Bool
    ) -> String {
        guard !isSample, inReach else { return reachLine }
        let capability: String
        if supportsWorkspace && supportsKeyedAsks && fullAccess {
            capability = word("phoneFilterCapTasksAndQueue", fallback: "Task actions and queued text")
        } else if supportsWorkspace && fullAccess {
            capability = word("phoneFilterCapTasksOnly", fallback: "Task actions · queued text unsupported")
        } else if supportsWorkspace {
            capability = word("phoneFilterCapReadOnly", fallback: "Read-only · task actions and queued text off")
        } else {
            capability = word("phoneFilterCapLegacy", fallback: "Legacy host · task actions and queued text unsupported")
        }
        return "\(reachLine) · \(capability)"
    }

    /// Builds Paired home rows using positional identifiers (`filter-home-current`, `filter-home-other-0`, ...).
    /// Sample never offers real kept homes. Inactive homes show stored human names and truthful reach only.
    public static func homeRows(
        currentName: String,
        currentPin: String?,
        currentLine: String,
        isSample: Bool,
        kept: PhoneKeptMacs,
        answering: [String: Bool],
        reachLabels: ReachLabels
    ) -> [HomeRow] {
        var rows = [
            HomeRow(
                id: currentHomeRowId,
                pin: isSample ? nil : currentPin,
                title: currentName,
                line: currentLine,
                isCurrent: true
            )
        ]
        guard !isSample else { return rows }
        for (index, mac) in kept.others.enumerated() {
            let reach: String
            switch answering[mac.pin] {
            case true: reach = reachLabels.answers
            case false: reach = reachLabels.notAnswering
            default: reach = reachLabels.looking
            }
            rows.append(
                HomeRow(
                    id: "\(otherHomeRowPrefix)\(index)",
                    pin: mac.pin,
                    title: mac.name,
                    line: reach,
                    isCurrent: false
                )
            )
        }
        return rows
    }

    /// Resolves a `filter-home-other-<index>` selection against the current `PhoneKeptMacs` reference.
    public static func targetPinForSelection(rowId: String, isSample: Bool, kept: PhoneKeptMacs) -> String? {
        guard !isSample, rowId.hasPrefix(otherHomeRowPrefix) else { return nil }
        guard let index = Int(rowId.dropFirst(otherHomeRowPrefix.count)),
              kept.others.indices.contains(index) else { return nil }
        return kept.others[index].pin
    }

    public static func focusOrder(projectIds: [String], homeIds: [String]) -> [String] {
        projectIds + homeIds
    }

    public static func initialFocus(projectFilterShown: Bool, savedProjectFocus: String?, allRowId: String) -> String {
        if projectFilterShown {
            return savedProjectFocus ?? allRowId
        }
        return currentHomeRowId
    }
}
