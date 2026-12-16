import Foundation
import Testing
@testable import InfinitaryKit

struct PhoneHomeFilterTests {
    private let studio = JoinedMac(
        addresses: ["100.82.4.17:47120"],
        pin: "pin-studio-secret-01",
        deviceID: "device-studio-id",
        name: "Northstar"
    )
    private let office = JoinedMac(
        addresses: ["10.20.1.9:47120"],
        pin: "pin-office-secret-02",
        deviceID: "device-office-id",
        name: "Workstation"
    )
    private let lab = JoinedMac(
        addresses: ["192.168.1.40:47120"],
        pin: "pin-lab-secret-03",
        deviceID: "device-lab-id",
        name: "Lab Mac"
    )

    @Test func filterVisibilityWithZeroOneAndMultipleHomes() {
        #expect(!PhoneHomeFilter.isOffered(projectFilterShown: false, isSample: false, otherKeptCount: 0))
        #expect(PhoneHomeFilter.isOffered(projectFilterShown: true, isSample: false, otherKeptCount: 0))
        #expect(PhoneHomeFilter.isOffered(projectFilterShown: false, isSample: false, otherKeptCount: 1))
        #expect(PhoneHomeFilter.isOffered(projectFilterShown: false, isSample: false, otherKeptCount: 2))
        #expect(!PhoneHomeFilter.isOffered(projectFilterShown: false, isSample: true, otherKeptCount: 2))
        #expect(PhoneHomeFilter.isOffered(projectFilterShown: true, isSample: true, otherKeptCount: 2))
    }

    @Test func allProjectsShowsAsksGoToGlobalOnlyWhereSupported() {
        let counts = "2 waiting on you · 1 working · 0 idle"
        let coordinator = PhoneHomeFilter.allProjectsLine(counts: counts, supportsWorkspace: true, isSample: false)
        #expect(coordinator.contains(counts))
        #expect(coordinator.contains("Global"))

        let legacy = PhoneHomeFilter.allProjectsLine(counts: counts, supportsWorkspace: false, isSample: false)
        #expect(legacy == counts)

        let sample = PhoneHomeFilter.allProjectsLine(counts: counts, supportsWorkspace: true, isSample: true)
        #expect(sample == counts)
    }

    @Test func currentHomeCapabilitiesAndTruthfulReach() {
        let fullCoord = PhoneHomeFilter.currentHomeLine(
            reachLine: "Live",
            isSample: false,
            inReach: true,
            supportsWorkspace: true,
            supportsKeyedAsks: true,
            fullAccess: true
        )
        #expect(fullCoord.contains("Live"))
        #expect(fullCoord.lowercased().contains("task actions"))
        #expect(fullCoord.lowercased().contains("queued text"))

        let noQueue = PhoneHomeFilter.currentHomeLine(
            reachLine: "Live",
            isSample: false,
            inReach: true,
            supportsWorkspace: true,
            supportsKeyedAsks: false,
            fullAccess: true
        )
        #expect(noQueue.lowercased().contains("task actions"))
        #expect(noQueue.lowercased().contains("unsupported"))

        let readOnly = PhoneHomeFilter.currentHomeLine(
            reachLine: "Live",
            isSample: false,
            inReach: true,
            supportsWorkspace: true,
            supportsKeyedAsks: true,
            fullAccess: false
        )
        #expect(readOnly.lowercased().contains("read-only"))

        let legacy = PhoneHomeFilter.currentHomeLine(
            reachLine: "Live",
            isSample: false,
            inReach: true,
            supportsWorkspace: false,
            supportsKeyedAsks: false,
            fullAccess: true
        )
        #expect(legacy.lowercased().contains("unsupported"))

        let notYetInReach = PhoneHomeFilter.currentHomeLine(
            reachLine: "Reaching your computer…",
            isSample: false,
            inReach: false,
            supportsWorkspace: true,
            supportsKeyedAsks: true,
            fullAccess: true
        )
        #expect(notYetInReach == "Reaching your computer…")

        let sample = PhoneHomeFilter.currentHomeLine(
            reachLine: "Sample",
            isSample: true,
            inReach: true,
            supportsWorkspace: true,
            supportsKeyedAsks: true,
            fullAccess: true
        )
        #expect(sample == "Sample")
    }

    @Test func pairedHomeRowsExcludePrivateDataAndUsePositionalSelectors() {
        let kept = PhoneKeptMacs(shown: studio, others: [office, lab])
        let rows = PhoneHomeFilter.homeRows(
            currentName: studio.name,
            currentPin: studio.pin,
            currentLine: "Live · Task actions and queued text",
            isSample: false,
            kept: kept,
            answering: [office.pin: true, lab.pin: false],
            reachLabels: .init(answers: "Answers now", notAnswering: "Not answering from here", looking: "Looking…")
        )
        #expect(rows.count == 3)
        #expect(rows[0].id == "filter-home-current")
        #expect(rows[0].isCurrent)
        #expect(rows[0].title == "Northstar")
        #expect(rows[1].id == "filter-home-other-0")
        #expect(!rows[1].isCurrent)
        #expect(rows[1].title == "Workstation")
        #expect(rows[1].line == "Answers now")
        #expect(rows[2].id == "filter-home-other-1")
        #expect(rows[2].title == "Lab Mac")
        #expect(rows[2].line == "Not answering from here")

        for row in rows {
            #expect(!row.id.contains(studio.pin))
            #expect(!row.id.contains(office.pin))
            #expect(!row.id.contains(lab.pin))
            #expect(!row.title.contains("100.82.4.17"))
            #expect(!row.line.contains("10.20.1.9"))
            #expect(!row.line.contains("192.168.1.40"))
            #expect(!row.line.contains(studio.deviceID))
            #expect(!row.line.contains(office.deviceID))
        }
    }

    @Test func unknownReachForInactiveHomeUsesLookingWithoutInferringCapabilities() {
        let kept = PhoneKeptMacs(shown: studio, others: [office])
        let rows = PhoneHomeFilter.homeRows(
            currentName: studio.name,
            currentPin: studio.pin,
            currentLine: "Live",
            isSample: false,
            kept: kept,
            answering: [:],
            reachLabels: .init(answers: "Answers now", notAnswering: "Not answering from here", looking: "Looking…")
        )
        #expect(rows.count == 2)
        #expect(rows[1].line == "Looking…")
        #expect(!rows[1].line.lowercased().contains("task"))
        #expect(!rows[1].line.lowercased().contains("queued"))
    }

    @Test func sampleNeverOffersRealKeptHomes() {
        let kept = PhoneKeptMacs(shown: studio, others: [office, lab])
        let rows = PhoneHomeFilter.homeRows(
            currentName: "Sample",
            currentPin: nil,
            currentLine: "Sample",
            isSample: true,
            kept: kept,
            answering: [office.pin: true, lab.pin: true],
            reachLabels: .init(answers: "Answers now", notAnswering: "Not answering from here", looking: "Looking…")
        )
        #expect(rows.count == 1)
        #expect(rows[0].id == "filter-home-current")
        #expect(rows[0].title == "Sample")
        #expect(rows[0].pin == nil)
    }

    @Test func selectionRechecksCurrentReferencesAndSwitchesOnlyValidTarget() {
        var kept = PhoneKeptMacs(shown: studio, others: [office, lab])
        #expect(PhoneHomeFilter.targetPinForSelection(rowId: "filter-home-other-0", isSample: false, kept: kept) == office.pin)
        #expect(PhoneHomeFilter.targetPinForSelection(rowId: "filter-home-other-1", isSample: false, kept: kept) == lab.pin)
        #expect(PhoneHomeFilter.targetPinForSelection(rowId: "filter-home-other-9", isSample: false, kept: kept) == nil)
        #expect(PhoneHomeFilter.targetPinForSelection(rowId: "filter-home-other-0", isSample: true, kept: kept) == nil)

        kept.forget(other: office.pin)
        #expect(PhoneHomeFilter.targetPinForSelection(rowId: "filter-home-other-0", isSample: false, kept: kept) == lab.pin)
        #expect(PhoneHomeFilter.targetPinForSelection(rowId: "filter-home-other-1", isSample: false, kept: kept) == nil)
    }

    @Test func keyboardFocusOrderAndInitialFocus() {
        let projectIds = ["all-projects", "p-1", "p-2"]
        let homeIds = ["filter-home-current", "filter-home-other-0"]

        let orderWithProjects = PhoneHomeFilter.focusOrder(projectIds: projectIds, homeIds: homeIds)
        #expect(orderWithProjects == ["all-projects", "p-1", "p-2", "filter-home-current", "filter-home-other-0"])
        #expect(PhoneHomeFilter.initialFocus(projectFilterShown: true, savedProjectFocus: "p-2", allRowId: "all-projects") == "p-2")
        #expect(PhoneHomeFilter.initialFocus(projectFilterShown: true, savedProjectFocus: nil, allRowId: "all-projects") == "all-projects")

        let orderHomesOnly = PhoneHomeFilter.focusOrder(projectIds: [], homeIds: homeIds)
        #expect(orderHomesOnly == ["filter-home-current", "filter-home-other-0"])
        #expect(PhoneHomeFilter.initialFocus(projectFilterShown: false, savedProjectFocus: "p-2", allRowId: "all-projects") == "filter-home-current")
    }
}
