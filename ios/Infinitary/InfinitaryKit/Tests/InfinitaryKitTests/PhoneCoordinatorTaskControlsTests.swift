import Foundation
import Testing
@testable import InfinitaryKit

struct PhoneCoordinatorTaskControlsTests {
    private func decodeTask(_ json: String) throws -> PhoneTask {
        try JSONDecoder().decode(PhoneTask.self, from: Data(json.utf8))
    }

    @Test func coordinatorRecordActionsFollowAllowlistAndState() throws {
        let working = try decodeTask("""
        {
          "id": "t-work",
          "key": "p1-t-work",
          "projectId": "project/1",
          "kind": "work",
          "title": "Fix contrast",
          "goal": "Fix contrast on garden club hero",
          "status": "active",
          "createdAt": 1700000000000,
          "startedAt": 1700000001000,
          "activity": "running",
          "blockedBy": [],
          "moves": {"start-task": {"ok": false}, "continue-task": {"ok": false}},
          "flags": {"blocked": false, "held": false, "needsYou": false, "ready": false}
        }
        """)
        let workActions = PhoneRecord.recordActions(working, coordinator: true, canChange: true)
        #expect(workActions.steer.enabled)
        #expect(workActions.stop.enabled)
        #expect(!workActions.allowsSteerMedia)
        #expect(!workActions.end.enabled)
        #expect(!(workActions.end.reason ?? "").isEmpty)
        #expect(!workActions.showCardUsesRun)

        // Steer text-only byte limit: 16,384 UTF-8 bytes allowed, 16,385 rejected, whitespace-only rejected.
        let maxText = String(repeating: "a", count: 16_384)
        #expect(PhoneRecord.steerFits(maxText, coordinator: true))
        #expect(!PhoneRecord.steerFits(maxText + "b", coordinator: true))
        #expect(!PhoneRecord.steerFits("   \n\t ", coordinator: true))

        let failed = try decodeTask("""
        {
          "id": "t-fail",
          "key": "p1-t-fail",
          "projectId": "project/1",
          "kind": "work",
          "title": "Export SVG",
          "goal": "Export constellation SVG labels",
          "status": "active",
          "createdAt": 1700000000000,
          "startedAt": 1700000001000,
          "activity": "interrupted",
          "problem": "Stopped by user",
          "blockedBy": [],
          "moves": {"start-task": {"ok": false}, "continue-task": {"ok": true}},
          "flags": {"blocked": false, "held": false, "needsYou": false, "ready": true}
        }
        """)
        let failActions = PhoneRecord.recordActions(failed, coordinator: true, canChange: true)
        #expect(failActions.bar?.next == .continue)
        #expect(failActions.next.enabled)
        #expect(!failActions.steer.enabled)
        #expect(!(failActions.steer.reason ?? "").isEmpty)
        #expect(!failActions.stop.enabled)
        #expect(!failActions.end.enabled)

        let asking = try decodeTask("""
        {
          "id": "t-ask",
          "key": "p1-t-ask",
          "projectId": "project/1",
          "kind": "work",
          "title": "Pick photo",
          "status": "active",
          "createdAt": 1700000000000,
          "startedAt": 1700000001000,
          "activity": "idle",
          "waitingCardId": "card-1-abc",
          "blockedBy": [],
          "moves": {"start-task": {"ok": false}, "continue-task": {"ok": false}},
          "flags": {"blocked": true, "held": false, "needsYou": true, "ready": false}
        }
        """)
        let askActions = PhoneRecord.recordActions(asking, coordinator: true, canChange: true)
        #expect(!askActions.steer.enabled)
        #expect(!askActions.stop.enabled)
        #expect(!askActions.showCardUsesRun)

        // Done/Landed must not allow continue-task even if moves["continue-task"].ok is true.
        let landed = try decodeTask("""
        {
          "id": "t-done",
          "key": "p1-t-done",
          "projectId": "project/1",
          "kind": "work",
          "title": "Landed work",
          "status": "done",
          "createdAt": 1700000000000,
          "startedAt": 1700000001000,
          "activity": "idle",
          "outcomeSummary": "Landed cleanly",
          "blockedBy": [],
          "moves": {"start-task": {"ok": false}, "continue-task": {"ok": true}},
          "flags": {"blocked": false, "held": false, "needsYou": false, "ready": true}
        }
        """)
        let doneActions = PhoneRecord.recordActions(landed, coordinator: true, canChange: true)
        #expect(!doneActions.next.enabled)
        #expect(!doneActions.steer.enabled)
        #expect(!doneActions.stop.enabled)
        let closed = PhoneRecord.closedLine(landed)
        #expect(closed != nil)

        // Read-only or removed task disables all mutating actions with a reason.
        let readOnly = PhoneRecord.recordActions(working, coordinator: true, canChange: false)
        #expect(!readOnly.steer.enabled)
        #expect(!readOnly.stop.enabled)
        let removed = PhoneRecord.recordActions(failed, coordinator: true, canChange: true, removed: true)
        #expect(!removed.next.enabled)
        #expect(!(removed.next.reason ?? "").isEmpty)

        // Legacy/sample preserves media steer, drop, and show-card run.
        let legacy = PhoneRecord.recordActions(working, coordinator: false, canChange: true)
        #expect(legacy.allowsSteerMedia)
        #expect(legacy.showCardUsesRun)
        #expect(legacy.end.enabled)
    }

    @Test func coordinatorRowMovesDisableUnsupportedActionsAndNormalizeSearch() throws {
        let working = try decodeTask("""
        {
          "id": "t-work",
          "key": "p1-t-work",
          "projectId": "project/1",
          "kind": "work",
          "title": "Fix contrast",
          "status": "active",
          "createdAt": 1700000000000,
          "startedAt": 1700000001000,
          "activity": "running",
          "blockedBy": [],
          "moves": {"start-task": {"ok": false}, "continue-task": {"ok": false}},
          "flags": {"blocked": false, "held": false, "needsYou": false, "ready": false}
        }
        """)
        let controls = PhoneRowMoves.rowControls(working, home: .working, coordinator: true)
        let items = PhoneRowMoves.longPress(working, lane: .working, controls: controls, coordinator: true)
        let entries = items.compactMap { item -> PhoneRowMoves.Entry? in
            if case .entry(let entry) = item { return entry }
            return nil
        }
        #expect(entries.first(where: { $0.id == .open })?.disabled == false)
        #expect(entries.first(where: { $0.id == .drop })?.disabled == true)
        #expect(entries.first(where: { $0.id == .pin })?.disabled == true)
        #expect(entries.first(where: { $0.id == .unqueue })?.disabled == true)

        let queued = try decodeTask("""
        {
          "id": "t-queue",
          "key": "p1-t-queue",
          "projectId": "project/1",
          "kind": "work",
          "title": "Queued item",
          "status": "open",
          "createdAt": 1700000000000,
          "blockedBy": [],
          "moves": {"start-task": {"ok": false}, "continue-task": {"ok": false}}
        }
        """)
        let qControls = PhoneRowMoves.rowControls(queued, home: .backlog, coordinator: true)
        #expect(qControls.start?.reason != nil)

        #expect(PhoneRowMoves.allowsCoordinatorRun("continue-task"))
        #expect(PhoneRowMoves.allowsCoordinatorRun("start-again"))
        #expect(!PhoneRowMoves.allowsCoordinatorRun("stop-task"))
        #expect(!PhoneRowMoves.allowsCoordinatorRun("drop-task"))
        #expect(!PhoneRowMoves.allowsCoordinatorRun("show-card"))

        #expect(PhoneTaskList.searchInput("   \n ") == .empty)
        let padded = "  " + String(repeating: "x", count: 200) + "  "
        #expect(PhoneTaskList.searchInput(padded) == .valid(String(repeating: "x", count: 200)))
        #expect(PhoneTaskList.searchInput(String(repeating: "x", count: 201)) == .tooLong)
    }

    @Test func resolveTaskDetectsRemovalAndFreshBoardTransitions() throws {
        let initial = try decodeTask("""
        {
          "id": "t-1",
          "key": "p1-t-1",
          "projectId": "project/1",
          "kind": "work",
          "title": "Run checks",
          "status": "active",
          "createdAt": 1700000000000,
          "startedAt": 1700000001000,
          "activity": "running",
          "blockedBy": [],
          "moves": {"start-task": {"ok": false}, "continue-task": {"ok": false}}
        }
        """)
        let stoppedOnBoard = try decodeTask("""
        {
          "id": "t-1",
          "key": "p1-t-1",
          "projectId": "project/1",
          "kind": "work",
          "title": "Run checks",
          "status": "active",
          "createdAt": 1700000000000,
          "startedAt": 1700000001000,
          "activity": "interrupted",
          "problem": "Stopped",
          "blockedBy": [],
          "moves": {"start-task": {"ok": false}, "continue-task": {"ok": true}}
        }
        """)
        let fresh = PhoneRecord.resolveTask(
            initial: initial,
            detail: initial,
            boardTask: stoppedOnBoard,
            boardLoaded: true,
            wasOnBoard: true,
            detailFailedMissing: false
        )
        #expect(!fresh.removed)
        #expect(fresh.task.activity == "interrupted")
        let freshActions = PhoneRecord.recordActions(fresh.task, coordinator: true, canChange: true, removed: fresh.removed)
        #expect(!freshActions.steer.enabled)
        #expect(!freshActions.stop.enabled)
        #expect(freshActions.next.enabled)

        let removed = PhoneRecord.resolveTask(
            initial: initial,
            detail: initial,
            boardTask: nil,
            boardLoaded: true,
            wasOnBoard: true,
            detailFailedMissing: false
        )
        #expect(removed.removed)
        let removedActions = PhoneRecord.recordActions(removed.task, coordinator: true, canChange: true, removed: removed.removed)
        #expect(!removedActions.steer.enabled)
        #expect(!removedActions.stop.enabled)
        #expect(!removedActions.next.enabled)
    }
}
