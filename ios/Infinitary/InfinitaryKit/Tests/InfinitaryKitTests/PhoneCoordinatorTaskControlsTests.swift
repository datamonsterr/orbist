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

        // Steer text-only byte limit: 16,384 UTF-8 bytes allowed, 16,385 rejected, whitespace-only rejected,
        // including multi-byte Unicode characters.
        let maxText = String(repeating: "a", count: 16_384)
        #expect(PhoneRecord.steerFits(maxText, coordinator: true))
        #expect(!PhoneRecord.steerFits(maxText + "b", coordinator: true))
        #expect(!PhoneRecord.steerFits("   \n\t ", coordinator: true))
        let maxEmoji = String(repeating: "😀", count: 4_096) // 4 bytes * 4096 = 16,384 UTF-8 bytes
        #expect(maxEmoji.utf8.count == 16_384)
        #expect(PhoneRecord.steerFits(maxEmoji, coordinator: true))
        #expect(!PhoneRecord.steerFits(maxEmoji + "a", coordinator: true))
        let maxCJK = String(repeating: "漢", count: 5_461) // 3 bytes * 5461 = 16,383 UTF-8 bytes
        #expect(PhoneRecord.steerFits(maxCJK + "a", coordinator: true))
        #expect(!PhoneRecord.steerFits(maxCJK + "ab", coordinator: true))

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

    @Test func coordinatorExecutionApprovalAndFailedContinueRules() throws {
        // Execution approval (requiredAction present even while activity == "running") is asking, so Steer and Stop are disabled.
        let execApproval = try decodeTask("""
        {
          "id": "t-exec",
          "key": "p1-t-exec",
          "projectId": "project/1",
          "kind": "work",
          "title": "Approve command",
          "status": "active",
          "createdAt": 1700000000000,
          "startedAt": 1700000001000,
          "activity": "running",
          "requiredAction": {"kind": "approval", "state": "ready", "summary": "Run tests"},
          "blockedBy": [],
          "moves": {"start-task": {"ok": false}, "continue-task": {"ok": false}}
        }
        """)
        let execActions = PhoneRecord.recordActions(execApproval, coordinator: true, canChange: true)
        #expect(!execActions.steer.enabled)
        #expect(!execActions.stop.enabled)

        // Missing or zero startedAt disables Steer and Stop even if active + running.
        let unstarted = try decodeTask("""
        {
          "id": "t-nostart",
          "key": "p1-t-nostart",
          "projectId": "project/1",
          "kind": "work",
          "title": "No start time",
          "status": "active",
          "createdAt": 1700000000000,
          "startedAt": 0,
          "activity": "running",
          "blockedBy": [],
          "moves": {"start-task": {"ok": false}, "continue-task": {"ok": false}}
        }
        """)
        let unstartedActions = PhoneRecord.recordActions(unstarted, coordinator: true, canChange: true)
        #expect(!unstartedActions.steer.enabled)
        #expect(!unstartedActions.stop.enabled)

        // Failed dropped coordinator item can Continue (start-again) when move is allowed, but user-dropped cannot.
        let failedDropped = try decodeTask("""
        {
          "id": "t-fdrop",
          "key": "p1-t-fdrop",
          "projectId": "project/1",
          "kind": "work",
          "title": "Failed run",
          "status": "dropped",
          "closedReason": "failed",
          "createdAt": 1700000000000,
          "startedAt": 1700000001000,
          "blockedBy": [],
          "moves": {"start-again": {"ok": true}}
        }
        """)
        let fdropActions = PhoneRecord.recordActions(failedDropped, coordinator: true, canChange: true)
        #expect(fdropActions.bar?.next == .startAgain)
        #expect(fdropActions.next.enabled)

        let userDropped = try decodeTask("""
        {
          "id": "t-udrop",
          "key": "p1-t-udrop",
          "projectId": "project/1",
          "kind": "work",
          "title": "Dropped manually",
          "status": "dropped",
          "createdAt": 1700000000000,
          "blockedBy": [],
          "moves": {"start-again": {"ok": true}}
        }
        """)
        let udropActions = PhoneRecord.recordActions(userDropped, coordinator: true, canChange: true)
        #expect(!udropActions.next.enabled)
    }

    @Test func resolveTaskAndAuthorizeActionPreventStaleAndRemovedWrites() throws {
        let staleDetail = try decodeTask("""
        {
          "id": "t-1",
          "key": "p1-t-1",
          "projectId": "project/1",
          "kind": "work",
          "title": "Export SVG",
          "status": "active",
          "updatedAt": 2000,
          "createdAt": 1700000000000,
          "startedAt": 1700000001000,
          "activity": "interrupted",
          "blockedBy": [],
          "moves": {"continue-task": {"ok": true}}
        }
        """)
        let boardRevoked = try decodeTask("""
        {
          "id": "t-1",
          "key": "p1-t-1",
          "projectId": "project/1",
          "kind": "work",
          "title": "Export SVG",
          "status": "active",
          "updatedAt": 1000,
          "createdAt": 1700000000000,
          "startedAt": 1700000001000,
          "activity": "interrupted",
          "blockedBy": [],
          "moves": {"continue-task": {"ok": false, "text": "Move revoked"}}
        }
        """)
        // Same status/activity, detail arrived later (updatedAt 2000 > 1000), board revoked continue-task.
        let resolved = PhoneRecord.resolveTask(
            initial: staleDetail,
            detail: staleDetail,
            boardTask: boardRevoked,
            boardLoaded: true,
            wasOnBoard: true,
            detailFailedMissing: false,
            coordinator: true
        )
        #expect(!resolved.removed)
        #expect(resolved.task.moves?["continue-task"]?.ok == false)

        // Detail-only task (never seen on board) does not fail closed as removed.
        let detailOnly = PhoneRecord.resolveTask(
            initial: staleDetail,
            detail: staleDetail,
            boardTask: nil,
            boardLoaded: true,
            wasOnBoard: false,
            detailFailedMissing: false,
            coordinator: true
        )
        #expect(!detailOnly.removed)

        // Exact move authorization: no current board -> refused; wrong move -> refused; valid move -> allowed.
        let noBoard = PhoneRecord.authorizeAction(
            .run("continue-task"),
            boardTask: nil,
            boardLoaded: false,
            wasOnBoard: true,
            detail: staleDetail,
            detailFailedMissing: false,
            initial: staleDetail,
            coordinator: true,
            canChange: true
        )
        #expect(!noBoard.enabled)
        #expect(noBoard.reason == PhoneMessages.phoneCardsSwipeStillLoading())
        #expect(noBoard.reason != PhoneRecord.controlWord("taskControlTaskRemoved", fallback: "This task is no longer on the board."))

        let genuinelyMissingPreBoard = PhoneRecord.authorizeAction(
            .run("continue-task"),
            boardTask: nil,
            boardLoaded: false,
            wasOnBoard: false,
            detail: staleDetail,
            detailFailedMissing: true,
            initial: staleDetail,
            coordinator: true,
            canChange: true
        )
        #expect(!genuinelyMissingPreBoard.enabled)
        #expect(genuinelyMissingPreBoard.reason == PhoneRecord.controlWord("taskControlTaskRemoved", fallback: "This task is no longer on the board."))

        let wrongMove = PhoneRecord.authorizeAction(
            .run("start-task"),
            boardTask: staleDetail,
            boardLoaded: true,
            wasOnBoard: true,
            detail: staleDetail,
            detailFailedMissing: false,
            initial: staleDetail,
            coordinator: true,
            canChange: true
        )
        #expect(!wrongMove.enabled)

        let validMove = PhoneRecord.authorizeAction(
            .run("continue-task"),
            boardTask: staleDetail,
            boardLoaded: true,
            wasOnBoard: true,
            detail: staleDetail,
            detailFailedMissing: false,
            initial: staleDetail,
            coordinator: true,
            canChange: true
        )
        #expect(validMove.enabled)

        // Show card only when waiting card is still valid in session cards.
        let waiting = try decodeTask("""
        {
          "id": "t-wait",
          "key": "p1-t-wait",
          "projectId": "project/1",
          "kind": "work",
          "title": "Answer",
          "status": "active",
          "createdAt": 1700000000000,
          "startedAt": 1700000001000,
          "activity": "idle",
          "waitingCardId": "card-1",
          "blockedBy": []
        }
        """)
        let validCardAuth = PhoneRecord.authorizeAction(
            .showCard,
            boardTask: waiting,
            boardLoaded: true,
            wasOnBoard: true,
            detail: waiting,
            detailFailedMissing: false,
            initial: waiting,
            coordinator: true,
            canChange: true,
            validWaitingCardIDs: ["card-1"]
        )
        #expect(validCardAuth.enabled)

        let staleCardAuth = PhoneRecord.authorizeAction(
            .showCard,
            boardTask: waiting,
            boardLoaded: true,
            wasOnBoard: true,
            detail: waiting,
            detailFailedMissing: false,
            initial: waiting,
            coordinator: true,
            canChange: true,
            validWaitingCardIDs: []
        )
        #expect(!staleCardAuth.enabled)
    }

    @Test func crewmateFooterPolicyAndSwiftUISourcePreserveStopSteerAndContinue() throws {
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
          "blockedBy": []
        }
        """)
        let workActions = PhoneRecord.recordActions(working, coordinator: true, canChange: true)
        let compactWork = PhoneRecord.crewmateFooterPolicy(working, live: nil, actions: workActions, compactIME: true)
        #expect(compactWork.showsCompactRow)
        #expect(compactWork.showsCompactStop)
        #expect(!compactWork.showsCrewStatus)
        #expect(!compactWork.showsContinue)

        let interrupted = try decodeTask("""
        {
          "id": "t-int",
          "key": "p1-t-int",
          "projectId": "project/1",
          "kind": "work",
          "title": "Resume work",
          "status": "active",
          "createdAt": 1700000000000,
          "startedAt": 1700000001000,
          "activity": "interrupted",
          "blockedBy": [],
          "moves": {"continue-task": {"ok": true}}
        }
        """)
        let intActions = PhoneRecord.recordActions(interrupted, coordinator: true, canChange: true)
        let normalInt = PhoneRecord.crewmateFooterPolicy(interrupted, live: nil, actions: intActions, compactIME: false)
        #expect(normalInt.showsCrewStatus)
        #expect(!normalInt.showsCompactRow)
        #expect(normalInt.showsContinue)

        // Parse PhoneTaskRecord.swift to verify the SwiftUI view uses the policy and does not hide crew-stop under !compactIME.
        let recordPath = URL(fileURLWithPath: #filePath)
            .resolvingSymlinksInPath()
            .deletingLastPathComponent() // InfinitaryKitTests
            .deletingLastPathComponent() // Tests
            .deletingLastPathComponent() // InfinitaryKit
            .deletingLastPathComponent() // Infinitary
            .appendingPathComponent("InfinitaryApp/PhoneTaskRecord.swift")
        let source = try String(contentsOf: recordPath, encoding: .utf8)
        #expect(!source.contains("if !compactIME { crewStatus }"))
        #expect(source.contains("crewmateFooterPolicy"))
        #expect(source.contains("accessibilityIdentifier(\"crew-stop\")"))
        #expect(source.contains("id: \"continue-task\""))
        #expect(source.contains("ViewThatFits"))
        #expect(source.contains("authorizeLive"))
        #expect(source.contains("restore?()"))
        #expect(source.contains("mergeRefusedCoordinatorSteerDraft"))
        #expect(source.contains("orbistPairingId"))
        #expect(source.contains("messageContext.taskID == sentTaskID"))

        let tasksPath = recordPath.deletingLastPathComponent().appendingPathComponent("PhoneTasks.swift")
        let tasksSource = try String(contentsOf: tasksPath, encoding: .utf8)
        #expect(tasksSource.contains("authorizeCoordinatorListMove"))
    }

    @Test func coordinatorSteerDraftMergePreservesFailedAndNewTypedWithoutTruncation() {
        #expect(PhoneRecord.mergeRefusedCoordinatorSteerDraft(failed: "First steer", current: "") == "First steer")
        #expect(PhoneRecord.mergeRefusedCoordinatorSteerDraft(failed: "First steer", current: "New typed") == "First steer\nNew typed")
        #expect(PhoneRecord.mergeRefusedCoordinatorSteerDraft(failed: "First steer", current: "First steer") == "First steer")
        #expect(PhoneRecord.mergeRefusedCoordinatorSteerDraft(failed: "", current: "New typed") == "New typed")

        let largeFailed = String(repeating: "a", count: 10_000)
        let largeCurrent = String(repeating: "b", count: 10_000)
        #expect(
            PhoneRecord.mergeRefusedCoordinatorSteerDraft(failed: largeFailed, current: largeCurrent)
                == "\(largeFailed)\n\(largeCurrent)"
        )
    }
}
