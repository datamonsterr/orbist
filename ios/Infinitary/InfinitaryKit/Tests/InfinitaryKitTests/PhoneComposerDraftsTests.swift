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
}
