import Foundation
import Testing
@testable import InfinitaryKit

@MainActor
struct PhoneComposerDraftsTests {
    private struct StubPhoto: Equatable, Sendable {
        let id: String
        let bytes: Int
    }

    @Test func isolatesTextPhotosReplacingAndProblemPerHomeAndProject() {
        var store = PhoneComposerDrafts<StubPhoto>()
        let sample = PhoneComposerDraftKey(homeId: "home-a", projectId: "p-sample")
        let observatory = PhoneComposerDraftKey(homeId: "home-a", projectId: "p-observatory")
        let global = PhoneComposerDraftKey(homeId: "home-a", projectId: nil)
        let otherHome = PhoneComposerDraftKey(homeId: "home-b", projectId: "p-sample")

        store.setText("garden draft", for: sample)
        store.setPhotos([StubPhoto(id: "sunflower", bytes: 120)], for: sample)
        store.setReplacing("ask-1", for: sample)
        store.setProblem("too large", for: sample)

        store.setText("sky draft", for: observatory)

        #expect(store.draft(for: observatory).text == "sky draft")
        #expect(store.draft(for: observatory).photos.isEmpty)
        #expect(store.draft(for: observatory).replacing == nil)
        #expect(store.draft(for: observatory).problem == nil)

        #expect(store.draft(for: global).text.isEmpty)
        #expect(store.draft(for: otherHome).text.isEmpty)

        #expect(store.draft(for: sample).text == "garden draft")
        #expect(store.draft(for: sample).photos == [StubPhoto(id: "sunflower", bytes: 120)])
        #expect(store.draft(for: sample).replacing == "ask-1")
        #expect(store.draft(for: sample).problem == "too large")
    }

    @Test func restoreSendTargetsOriginalProjectNotCurrentScope() {
        var store = PhoneComposerDrafts<StubPhoto>()
        let sample = PhoneComposerDraftKey(homeId: "home-a", projectId: "p-sample")
        let observatory = PhoneComposerDraftKey(homeId: "home-a", projectId: "p-observatory")

        store.setText("plant swap", for: sample)
        store.setPhotos([StubPhoto(id: "p1", bytes: 50)], for: sample)
        store.setReplacing("ask-9", for: sample)

        let pending = store.beginSend(for: sample)
        #expect(pending != nil)
        #expect(store.draft(for: sample).text.isEmpty)
        #expect(store.draft(for: sample).photos.isEmpty)
        #expect(store.draft(for: sample).replacing == nil)

        // User switches to Observatory and starts typing there, plus types a follow-up in Sample.
        store.setText("observatory note", for: observatory)
        store.setText("follow-up", for: sample)

        if let pending {
            store.restoreSend(pending, mergePhotos: { restored, existing in restored + existing })
        }

        #expect(store.draft(for: observatory).text == "observatory note")
        #expect(store.draft(for: observatory).photos.isEmpty)
        #expect(store.draft(for: sample).text == "plant swap\nfollow-up")
        #expect(store.draft(for: sample).photos == [StubPhoto(id: "p1", bytes: 50)])
    }

    @Test func asyncPhotoLoadTargetsOriginalProjectAndIgnoresPurgedHome() {
        var store = PhoneComposerDrafts<StubPhoto>()
        let sample = PhoneComposerDraftKey(homeId: "home-a", projectId: "p-sample")
        let observatory = PhoneComposerDraftKey(homeId: "home-a", projectId: "p-observatory")

        let ticket = store.beginPhotoLoad(for: sample)
        #expect(store.draft(for: sample).isLoading)
        #expect(!store.draft(for: observatory).isLoading)

        // User switches to Observatory before decode finishes.
        store.finishPhotoLoad(ticket, photos: [StubPhoto(id: "late", bytes: 80)], problem: nil)

        #expect(!store.draft(for: sample).isLoading)
        #expect(store.draft(for: sample).photos == [StubPhoto(id: "late", bytes: 80)])
        #expect(store.draft(for: observatory).photos.isEmpty)

        // Now start another load + send, then purge home (e.g. leave sample or revocation).
        let staleTicket = store.beginPhotoLoad(for: observatory)
        store.setText("before purge", for: observatory)
        let stalePending = store.beginSend(for: observatory)

        store.purgeHome("home-a")

        store.finishPhotoLoad(staleTicket, photos: [StubPhoto(id: "ghost", bytes: 10)], problem: "err")
        if let stalePending {
            store.restoreSend(stalePending, mergePhotos: { $0 + $1 })
        }

        #expect(store.draft(for: observatory).text.isEmpty)
        #expect(store.draft(for: observatory).photos.isEmpty)
        #expect(store.draft(for: observatory).problem == nil)
        #expect(!store.draft(for: observatory).isLoading)
    }

    @Test func conversePayloadUsesImagesAndOmitsNullFocus() {
        let globalPayload = PhoneComposerDrafts<StubPhoto>.conversePayload(
            text: "hello",
            images: [["data": "abc"]],
            focusedProjectId: nil,
            replaces: nil,
            extraFields: ["visibleCardId": "c1", "focusedProjectId": "stale-focus"]
        )
        #expect(globalPayload["text"] as? String == "hello")
        #expect((globalPayload["images"] as? [[String: Any]])?.count == 1)
        #expect(globalPayload["pictures"] == nil)
        #expect(globalPayload["focusedProjectId"] == nil)
        #expect(globalPayload["visibleCardId"] as? String == "c1")

        let scopedPayload = PhoneComposerDrafts<StubPhoto>.conversePayload(
            text: "scoped",
            images: [],
            focusedProjectId: "p-observatory",
            replaces: "ask-2",
            extraFields: [:]
        )
        #expect(scopedPayload["focusedProjectId"] as? String == "p-observatory")
        #expect(scopedPayload["replaces"] as? String == "ask-2")
        #expect(scopedPayload["pictures"] == nil)
    }

    @Test func preservesDormantDraftsAcrossComputerSwitchAndPurgesOnlyTargetHome() {
        var store = PhoneComposerDrafts<StubPhoto>()
        let homeA = PhoneComposerDraftKey(homeId: "pin-a", projectId: "p-sample")
        let homeB = PhoneComposerDraftKey(homeId: "pin-b", projectId: "p-sample")

        store.setText("draft on A", for: homeA)
        store.setPhotos([StubPhoto(id: "a1", bytes: 40)], for: homeA)

        // Switch to B: B sees empty, types its own draft.
        #expect(store.draft(for: homeB).text.isEmpty)
        store.setText("draft on B", for: homeB)

        // Switch back to A: A's dormant draft and photos are preserved.
        #expect(store.draft(for: homeA).text == "draft on A")
        #expect(store.draft(for: homeA).photos == [StubPhoto(id: "a1", bytes: 40)])

        // Purge A (forget/leave/revocation/new grant): A is cleared, B is untouched.
        store.purgeHome("pin-a")
        #expect(store.draft(for: homeA).text.isEmpty)
        #expect(store.draft(for: homeA).photos.isEmpty)
        #expect(store.draft(for: homeB).text == "draft on B")
    }

    @Test func sendUsesValidatedReplacesOnlyAndBlocksScopedReadOnlyDegrade() {
        var store = PhoneComposerDrafts<StubPhoto>()
        let sample = PhoneComposerDraftKey(homeId: "pin-a", projectId: "p-sample")
        store.setText("updated text", for: sample)
        store.setReplacing("stale-ask", for: sample)

        // When validation rejects replacing (e.g. newest changed or host lost take-back), pending.replacing must be nil.
        let pending = store.beginSend(for: sample, validatedReplaces: nil)
        #expect(pending?.replacing == nil)
        let payload = PhoneComposerDrafts<StubPhoto>.conversePayload(
            text: pending?.text ?? "",
            images: [],
            focusedProjectId: sample.projectId,
            replaces: pending?.replacing,
            extraFields: [:]
        )
        #expect(payload["replaces"] == nil)

        // Read-only host must never degrade a scoped send to raw unscoped Global text,
        // while preserving legacy plain read-only sends when projectId is nil.
        #expect(!PhoneComposerDrafts<StubPhoto>.allowsSend(canChange: false, projectId: "p-sample"))
        #expect(PhoneComposerDrafts<StubPhoto>.allowsSend(canChange: false, projectId: nil))
        #expect(PhoneComposerDrafts<StubPhoto>.allowsSend(canChange: true, projectId: "p-sample"))
    }

    @Test func queueingBlocksBothQueueAndSendIncludingOnlineTransitionAndAllowsEditingAndUnrelatedDrafts() throws {
        var store = PhoneComposerDrafts<StubPhoto>()
        let sample = PhoneComposerDraftKey(homeId: "home-a", projectId: "p-sample")
        let observatory = PhoneComposerDraftKey(homeId: "home-a", projectId: "p-observatory")

        store.setText("original ask", for: sample)
        store.setPhotos([StubPhoto(id: "photo-1", bytes: 100)], for: sample)
        store.setText("other draft", for: observatory)

        let maybeTicket = store.beginQueue(for: sample)
        let ticket = try #require(maybeTicket)
        #expect(store.draft(for: sample).isQueueing)
        #expect(!store.allowsQueue(for: sample, showQueueButton: true, replaces: nil))
        // Even if the connection becomes online while enqueue is still writing, send (and keyboard shortcut) must stay blocked for this draft.
        #expect(!store.allowsSend(for: sample, canMessage: true, canChange: true))
        // Unrelated drafts remain unblocked.
        #expect(store.allowsQueue(for: observatory, showQueueButton: true, replaces: nil))
        #expect(store.allowsSend(for: observatory, canMessage: true, canChange: true))

        // Editing the same draft while queueing is allowed and newer words + photo are preserved on success.
        store.setText("original ask\nnewer words", for: sample)
        #expect(store.draft(for: sample).isQueueing)
        let finished1 = store.finishQueue(ticket, succeeded: true)
        #expect(finished1)
        #expect(!store.draft(for: sample).isQueueing)
        #expect(store.draft(for: sample).text == "original ask\nnewer words")
        #expect(store.draft(for: sample).photos == [StubPhoto(id: "photo-1", bytes: 100)])
        #expect(store.allowsSend(for: sample, canMessage: true, canChange: true))

        // Unedited draft clears text on success while keeping photos.
        store.setText("unchanged ask", for: sample)
        let maybeTicket2 = store.beginQueue(for: sample)
        let ticket2 = try #require(maybeTicket2)
        let finished2 = store.finishQueue(ticket2, succeeded: true)
        #expect(finished2)
        #expect(store.draft(for: sample).text.isEmpty)
        #expect(store.draft(for: sample).photos == [StubPhoto(id: "photo-1", bytes: 100)])

        // Failure releases queueing, keeps text and photo, and surfaces the problem.
        store.setText("retry me", for: sample)
        let maybeTicket3 = store.beginQueue(for: sample)
        let ticket3 = try #require(maybeTicket3)
        let finished3 = store.finishQueue(ticket3, succeeded: false, problem: "save failed")
        #expect(finished3)
        #expect(!store.draft(for: sample).isQueueing)
        #expect(store.draft(for: sample).text == "retry me")
        #expect(store.draft(for: sample).photos == [StubPhoto(id: "photo-1", bytes: 100)])
        #expect(store.draft(for: sample).problem == "save failed")
    }

    @Test func lateQueueCallbackAfterPurgeDoesNotClearNewDraftOrReactivateUI() throws {
        var store = PhoneComposerDrafts<StubPhoto>()
        let sample = PhoneComposerDraftKey(homeId: "home-a", projectId: "p-sample")
        store.setText("before purge", for: sample)

        let maybeStaleTicket = store.beginQueue(for: sample)
        let staleTicket = try #require(maybeStaleTicket)
        store.purgeHome("home-a")

        store.setText("fresh draft", for: sample)
        #expect(!store.isValid(staleTicket))
        let finished = store.finishQueue(staleTicket, succeeded: true)
        #expect(!finished)
        #expect(store.draft(for: sample).text == "fresh draft")
        #expect(!store.draft(for: sample).isQueueing)
    }

    @Test func recoverTextPreservesExistingTextAndPhotosAndAvoidsDuplicatesOnRepeatedTaps() {
        var store = PhoneComposerDrafts<StubPhoto>()
        let allProjects = PhoneComposerDraftKey(homeId: "home-a", projectId: nil)

        store.setText("existing", for: allProjects)
        store.setPhotos([StubPhoto(id: "p1", bytes: 42)], for: allProjects)

        store.recoverText("refused ask", to: allProjects)
        #expect(store.draft(for: allProjects).text == "existing\nrefused ask")
        #expect(store.draft(for: allProjects).photos == [StubPhoto(id: "p1", bytes: 42)])

        // Repeated tap must not append duplicate text.
        store.recoverText("refused ask", to: allProjects)
        #expect(store.draft(for: allProjects).text == "existing\nrefused ask")
    }
}
