import InfinitaryKit
import SwiftUI

/// The Conversation's reading, kept while the sheet is away so a card opened from it returns to the same view and
/// place (INF-6337's plan; docs/ios.md, "Talk and tasks"). The rounds are the computer's pages, merged as read.
@MainActor @Observable final class PhoneConversationModel {
    enum Show: Hashable { case everything, cards }

    /// A card a tile opened on Home; the Conversation comes back once Home showed it and it left.
    struct Opened: Equatable { let id: String; var shown: Bool }

    /// The desktop's page: as many rounds as one read answers by default (`CONVERSATION_PAGE`).
    static let pageSize = 30

    var show: Show = .everything
    /// The round at the top of the reading when the sheet went away.
    var place: String?
    var opened: Opened?
    var unavailableCard: String?
    var history = PhoneConversationHistory()

    var rounds: [PhoneConversationRound] { history.rounds }
    var more: Bool { history.more }
    var read: Bool { history.read }
    var partial: Bool { history.partial }
    var readingEarlier: Bool { history.readingEarlier }
    var isSearching: Bool { history.isSearching }
    var canLoadEarlier: Bool { history.canLoadEarlier }

    private func homeKey(for session: ReadOnlySession) -> String {
        "\(session.mac.pin)::\(session.orbistPairingId ?? "")"
    }

    func syncScope(_ session: ReadOnlySession, outbox: PhoneOutboxSessionCoordinator? = nil) {
        let focus = session.conversationFocus
        let home = homeKey(for: session)
        let changed = history.homeKey != home || history.readFor != focus
        let cached = session.cachedConversation(for: focus)
        history.activateScope(homeKey: home, focus: focus, cached: cached)
        if changed { unavailableCard = nil }
        if cached == nil, let outbox {
            Task { @MainActor [weak self, weak session] in
                guard let self, let session, self.history.homeKey == home, self.history.readFor == focus,
                      !self.history.read else { return }
                let restored = await outbox.loadCachedConversationRounds(for: focus)
                guard !restored.isEmpty, self.history.homeKey == home, self.history.readFor == focus,
                      !self.history.read else { return }
                let entry = PhoneConversationCache.Entry(rounds: restored, more: false, read: true, partial: false, readAt: nil)
                session.cacheConversation(entry, for: focus)
                self.history.activateScope(homeKey: home, focus: focus, cached: entry)
            }
        }
    }

    /// What Everything draws, newest first: the pages read, with the last turn's live reply and a message sent since
    /// the newest page was read; the last turn alone until the first page arrives or when the computer cannot read it.
    func shown(_ turn: PhoneLastTurn?) -> [PhoneConversationRound] {
        history.shown(turn)
    }

    func filteredRounds(_ turn: PhoneLastTurn?) -> [PhoneConversationRound] {
        history.filteredRounds(turn)
    }

    /// The newest page again; rounds read earlier for the same focus stay, and how many remain keeps the deepest
    /// page's word.
    func readNewest(_ session: ReadOnlySession, outbox: PhoneOutboxSessionCoordinator? = nil) async {
        syncScope(session, outbox: outbox)
        let turn = session.lastTurn
        let focus = session.conversationFocus
        let home = homeKey(for: session)
        do {
            let page = try await session.readConversation(limit: Self.pageSize, projectId: focus)
            if let entry = history.applyReadNewest(
                page: page,
                turnBefore: turn,
                currentTurn: session.lastTurn,
                focusAtStart: focus,
                currentFocus: session.conversationFocus,
                homeAtStart: home,
                currentHome: homeKey(for: session)
            ) {
                session.cacheConversation(entry, for: focus)
                await outbox?.cacheConversationRounds(entry.rounds, for: focus)
            }
        } catch PhoneError.refused, PhoneError.invalidReply {
            if let entry = history.applyReadNewestFailure(
                partialError: true,
                focusAtStart: focus,
                currentFocus: session.conversationFocus,
                homeAtStart: home,
                currentHome: homeKey(for: session)
            ) {
                session.cacheConversation(entry, for: focus)
            }
        } catch {}
    }

    /// The page before the oldest round read.
    func readEarlier(_ session: ReadOnlySession, outbox: PhoneOutboxSessionCoordinator? = nil) async {
        guard history.read, !history.partial, history.more, !history.readingEarlier,
              let oldest = history.rounds.last else { return }
        let focus = session.conversationFocus
        let home = homeKey(for: session)
        history.readingEarlier = true
        defer { history.readingEarlier = false }
        guard let page = try? await session.readConversation(before: oldest, limit: Self.pageSize, projectId: focus) else {
            return
        }
        if let entry = history.applyReadEarlier(
            page: page,
            focusAtStart: focus,
            currentFocus: session.conversationFocus,
            homeAtStart: home,
            currentHome: homeKey(for: session)
        ) {
            session.cacheConversation(entry, for: focus)
            await outbox?.cacheConversationRounds(entry.rounds, for: focus)
        }
    }

    /// Reads back until `id` is among the rounds, for a strip round older than the first page; `id` is one a page gave,
    /// never one the phone holds (`PhoneConversation.heldOnPhone`), which no page reaches.
    func reach(_ id: String, _ session: ReadOnlySession, outbox: PhoneOutboxSessionCoordinator? = nil) async {
        while history.read, !history.partial, history.more, !history.rounds.contains(where: { $0.id == id }) {
            let before = history.rounds.count
            await readEarlier(session, outbox: outbox)
            if history.rounds.count == before { return }
        }
    }
}

/// The phone's Conversation (INF-6337's plan, part 3): the whole conversation, opened from the strip. Everything
/// draws each round oldest first, with day and time marks; Cards lists the cards waiting on the captain, then the ones
/// they answered. A card's tile opens it on Home, and the Conversation returns when the card leaves.
struct PhoneConversationSheet: View {
    let session: ReadOnlySession
    @Bindable var model: PhoneConversationModel
    /// The strip round pressed to open it, brought into view once read.
    let landing: String?
    let openCard: (String) -> Void
    var onCopyToDraft: ((PhoneOutboxSessionCoordinator.ResolvedDraftRecovery) -> Void)? = nil
    @Environment(\.phoneOutbox) private var outbox
    @Environment(\.dismiss) private var dismiss
    @Environment(\.verticalSizeClass) private var verticalSize
    @State private var position: String?
    @State private var pending: String?
    @State private var discardConfirmAsk: PhoneOutboxAsk?
    @State private var retryingAskID: String?

    private var compact: Bool { verticalSize == .compact }

    private var showPicker: some View {
        Picker(PhoneMessages.shellConversationShow(), selection: $model.show) {
            Text(PhoneMessages.shellConversationEverything()).tag(PhoneConversationModel.Show.everything)
            Text(PhoneMessages.shellConversationCards()).tag(PhoneConversationModel.Show.cards)
        }.pickerStyle(.segmented).labelsHidden()
            .accessibilityIdentifier("conversation-show")
    }

    var body: some View {
        NavigationStack {
            VStack(spacing: 0) {
                if !compact {
                    showPicker
                        .padding(.horizontal, PhoneTheme.space4).padding(.bottom, PhoneTheme.space2)
                }
                if model.show == .everything {
                    searchBar
                }
                switch model.show {
                case .everything: everything.frame(maxHeight: .infinity)
                case .cards: cards.frame(maxHeight: .infinity)
                }
            }
            .phoneTitle(compact ? "" : PhoneMessages.shellConversationHeading())
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                if compact {
                    ToolbarItem(placement: .principal) {
                        showPicker.frame(maxWidth: 220)
                    }
                }
                ToolbarItem(placement: .confirmationAction) {
                    Button(PhoneMessages.phoneCommonDone()) { dismiss() }.accessibilityIdentifier("close-conversation")
                }
            }
        }
        .font(PhoneFont.body).foregroundStyle(PhoneTheme.text).tint(PhoneTheme.accent)
        .presentationDetents([.medium, .large]).presentationDragIndicator(.visible)
        // On an iPad, about the page width the desktop gives the Conversation; on an iPhone, the whole width.
        .presentationSizing(.page)
        .phoneSheetSurface()
        .onAppear {
            model.syncScope(session, outbox: outbox)
            pending = landing
            position = landing ?? model.place ?? model.shown(session.lastTurn).first?.id
        }
        .onChange(of: session.conversationFocus) { _, _ in model.syncScope(session, outbox: outbox) }
        .onChange(of: session.orbistPairingId) { _, _ in model.syncScope(session, outbox: outbox) }
        .onDisappear { model.place = position }
        // Read on opening, again whenever the newest rounds changed or the project focus moved, once the computer is
        // back in reach after a read that could not finish, and for a reading the composer started afresh while the
        // sheet stayed up.
        .task(id: ReadKey(revision: session.conversationRevision, focus: session.conversationFocus,
                          inReach: session.contact == "in-reach", pairingId: session.orbistPairingId,
                          model: ObjectIdentifier(model))) {
            await model.readNewest(session, outbox: outbox)
            if let pending { await model.reach(pending, session, outbox: outbox) }
        }
        .confirmationDialog(
            String(localized: "outboxDiscardConfirmTitle", table: "Workspace"),
            isPresented: Binding(
                get: { discardConfirmAsk != nil },
                set: { if !$0 { discardConfirmAsk = nil } }
            ),
            titleVisibility: .visible,
            presenting: discardConfirmAsk
        ) { ask in
            Button(String(localized: "outboxDiscardConfirmRemove", table: "Workspace"), role: .destructive) {
                let id = ask.id
                discardConfirmAsk = nil
                Task { try? await outbox?.discard(askID: id) }
            }
            .accessibilityIdentifier("discard-ask-confirm")
            Button(String(localized: "outboxDiscardConfirmKeep", table: "Workspace"), role: .cancel) {
                discardConfirmAsk = nil
            }
        } message: { ask in
            if ask.status == .uncertain {
                Text(String(format: String(localized: "outboxDiscardUncertainWarning", table: "Workspace"), session.mac.name))
            }
        }
    }

    private struct ReadKey: Equatable {
        let revision: Int
        let focus: String?
        let inReach: Bool
        let pairingId: String?
        let model: ObjectIdentifier
    }

    private var searchBar: some View {
        let loaded = model.shown(session.lastTurn)
        let matched = model.filteredRounds(session.lastTurn)
        return VStack(alignment: .leading, spacing: PhoneTheme.space1) {
            HStack(spacing: PhoneTheme.space2) {
                TextField(String(localized: "conversationSearchPlaceholder", table: "Workspace"),
                          text: $model.history.searchQuery)
                    .textInputAutocapitalization(.never)
                    .autocorrectionDisabled()
                    .submitLabel(.search)
                    .padding(.horizontal, PhoneTheme.space3)
                    .frame(minHeight: 44)
                    .background(PhoneTheme.surface, in: RoundedRectangle(cornerRadius: PhoneTheme.controlRadius, style: .continuous))
                    .overlay { RoundedRectangle(cornerRadius: PhoneTheme.controlRadius, style: .continuous).strokeBorder(PhoneTheme.line) }
                    .accessibilityIdentifier("conversation-search")
                Button {
                    model.history.searchQuery = ""
                } label: {
                    Text(String(localized: "conversationClearSearch", table: "Workspace"))
                        .font(PhoneFont.callout)
                        .padding(.horizontal, PhoneTheme.space2)
                        .frame(minWidth: 44, minHeight: 44)
                        .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .foregroundStyle(model.history.searchQuery.isEmpty ? PhoneTheme.muted : PhoneTheme.accent)
                .disabled(model.history.searchQuery.isEmpty)
                .accessibilityIdentifier("conversation-clear-search")
            }
            if model.isSearching {
                Text(matchCountText(matched: matched.count, loaded: loaded.count))
                    .font(PhoneFont.caption)
                    .foregroundStyle(PhoneTheme.secondary)
                    .lineLimit(1)
                    .minimumScaleFactor(0.85)
            }
        }
        .padding(.horizontal, PhoneTheme.space4)
        .padding(.bottom, compact ? PhoneTheme.space1 : PhoneTheme.space2)
    }

    private func matchCountText(matched: Int, loaded: Int) -> String {
        PhoneConversationMatchFormat.format(matched: matched, loaded: loaded) { key in
            switch key {
            case "conversationMatchRound":
                String(localized: "conversationMatchRound", defaultValue: "1 matching round", table: "Workspace")
            case "conversationMatchRounds":
                String(localized: "conversationMatchRounds", defaultValue: "%lld matching rounds", table: "Workspace")
            case "conversationLoadedRound":
                String(localized: "conversationLoadedRound", defaultValue: "1 loaded round", table: "Workspace")
            case "conversationLoadedRounds":
                String(localized: "conversationLoadedRounds", defaultValue: "%lld loaded rounds", table: "Workspace")
            case "conversationMatchCount":
                String(localized: "conversationMatchCount", defaultValue: "%1$@ in %2$@", table: "Workspace")
            default:
                key
            }
        }
    }

    private var everything: some View {
        let rounds = model.filteredRounds(session.lastTurn)
        let newestMessage = rounds.first(where: \.sentAsMessage)?.id
        let visiblePending = (outbox?.pending ?? []).filter { $0.scope.matches(filterFocus: session.conversationFocus) }
        return ScrollView {
            LazyVStack(alignment: .leading, spacing: PhoneTheme.space4) {
                if !visiblePending.isEmpty {
                    pendingAsksSection(visiblePending)
                }
                if model.partial {
                    Text(PhoneMessages.shellConversationPartial()).font(PhoneFont.caption).foregroundStyle(PhoneTheme.muted)
                        .frame(maxWidth: .infinity).multilineTextAlignment(.center).accessibilityIdentifier("conversation-partial")
                }
                if model.canLoadEarlier {
                    if model.readingEarlier {
                        Text(PhoneMessages.shellConversationReadingEarlier()).font(PhoneFont.caption).foregroundStyle(PhoneTheme.muted)
                            .frame(maxWidth: .infinity).frame(minHeight: 44)
                    } else {
                        Button {
                            Task { await model.readEarlier(session, outbox: outbox) }
                        } label: {
                            Text(String(localized: "conversationLoadEarlier", table: "Workspace"))
                                .font(PhoneFont.callout)
                                .foregroundStyle(PhoneTheme.accent)
                                .frame(maxWidth: .infinity, minHeight: 44)
                                .contentShape(Rectangle())
                        }
                        .buttonStyle(.plain)
                        .accessibilityIdentifier("conversation-load-earlier")
                    }
                }
                if model.isSearching && rounds.isEmpty {
                    Text(String(localized: "conversationNoMatches", table: "Workspace"))
                        .font(PhoneFont.callout).foregroundStyle(PhoneTheme.muted)
                        .frame(maxWidth: .infinity).multilineTextAlignment(.center).padding(.top, PhoneTheme.space5)
                        .accessibilityIdentifier("conversation-no-matches")
                } else if rounds.isEmpty && visiblePending.isEmpty && (model.read || session.lastTurn == nil) {
                    Text(PhoneMessages.shellConversationEmpty()).font(PhoneFont.callout).foregroundStyle(PhoneTheme.muted)
                        .frame(maxWidth: .infinity).multilineTextAlignment(.center).padding(.top, PhoneTheme.space5)
                        .accessibilityIdentifier("conversation-empty")
                }
                // Oldest at the top: the newest round sits at the foot, nearest the message box.
                let oldestFirst = Array(rounds.reversed())
                ForEach(Array(oldestFirst.enumerated()), id: \.element.id) { index, round in
                    let before = index > 0 ? oldestFirst[index - 1] : nil
                    PhoneConversationRoundView(round: round, before: before,
                                               working: session.firstmateBusy && round.id == newestMessage,
                                               openCard: openCard)
                        .id(round.id)
                }
            }
            .scrollTargetLayout()
            .padding(.horizontal, PhoneTheme.space5).padding(.vertical, PhoneTheme.space4)
        }
        .defaultScrollAnchor(.bottom)
        .scrollPosition(id: $position, anchor: .center)
        .onChange(of: rounds.map(\.id)) { _, ids in
            guard let pending, ids.contains(pending) else { return }
            position = pending; self.pending = nil
        }
        .accessibilityIdentifier("conversation-scroll")
    }

    private var cards: some View {
        let waiting = PhoneConversation.prioritizedWaiting(session.cards, focus: session.projectFocus, board: session.board)
        let answered = PhoneConversation.answered(model.shown(session.lastTurn), waiting: Set(waiting.map(\.id)))
        return ScrollView {
            VStack(alignment: .leading, spacing: PhoneTheme.space5) {
                if let unavailable = model.unavailableCard {
                    Text(unavailable).font(PhoneFont.caption).foregroundStyle(PhoneTheme.warning)
                        .frame(maxWidth: .infinity, alignment: .leading)
                }
                if waiting.isEmpty && answered.isEmpty {
                    Text(PhoneMessages.shellConversationNoCards()).font(PhoneFont.callout).foregroundStyle(PhoneTheme.muted)
                        .frame(maxWidth: .infinity).padding(.top, PhoneTheme.space5).accessibilityIdentifier("conversation-no-cards")
                }
                if !waiting.isEmpty {
                    section(PhoneMessages.shellConversationWaitingOnYou(), id: "waiting") {
                        ForEach(waiting) { card in
                            PhoneConversationTile(id: card.id, title: card.title,
                                                  presentation: PhoneConversation.presentation(card), taskKey: nil, open: openCard)
                            Text(PhoneConversationTime.when(card.value["createdAt"].numeric ?? 0))
                                .font(PhoneFont.caption).foregroundStyle(PhoneTheme.muted)
                        }
                    }
                }
                if !answered.isEmpty {
                    section(PhoneMessages.shellConversationAnswered(), id: "answered") {
                        ForEach(answered, id: \.card.id) { answered in
                            PhoneConversationTile(id: answered.card.id, title: answered.card.title,
                                                  presentation: answered.card.presentation, taskKey: answered.card.taskKey, open: openCard)
                            Text("\(answered.round.kind == .choice ? PhoneMessages.shellConversationYouChose(label: answered.round.you) : PhoneMessages.shellConversationYouReplied(words: answered.round.cue)) · \(PhoneConversationTime.when(answered.at))")
                                .font(PhoneFont.caption).foregroundStyle(PhoneTheme.muted).lineLimit(2)
                        }
                    }
                }
            }.padding(.horizontal, PhoneTheme.space5).padding(.vertical, PhoneTheme.space4)
        }
        .accessibilityIdentifier("conversation-cards")
    }

    private func pendingAsksSection(_ asks: [PhoneOutboxAsk]) -> some View {
        VStack(alignment: .leading, spacing: PhoneTheme.space2) {
            Text(String(localized: "outboxPendingSectionTitle", table: "Workspace").uppercased())
                .font(PhoneFont.label).tracking(PhoneFont.labelTracking).foregroundStyle(PhoneTheme.muted)
                .accessibilityAddTraits(.isHeader)
            ForEach(asks) { ask in
                pendingAskRow(ask)
            }
        }
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier("pending-asks")
    }

    private func pendingAskRow(_ ask: PhoneOutboxAsk) -> some View {
        let isRefused: Bool = if case .refused = ask.status { true } else { false }
        let borderColor = isRefused ? PhoneTheme.danger : PhoneTheme.warning
        return VStack(alignment: .leading, spacing: PhoneTheme.space2) {
            HStack(spacing: PhoneTheme.space2) {
                Text("\(pendingStatusTitle(ask.status)) · \(pendingScopeTitle(ask.scope))")
                    .font(PhoneFont.mono)
                    .foregroundStyle(borderColor)
                    .lineLimit(2)
                Spacer(minLength: PhoneTheme.space2)
                Text(PhoneConversationTime.when(Double(ask.createdAtMs)))
                    .font(PhoneFont.mono)
                    .foregroundStyle(PhoneTheme.muted)
            }
            Text(ask.text)
                .font(PhoneFont.callout)
                .foregroundStyle(PhoneTheme.text)
                .textSelection(.enabled)
            Text(pendingExplanation(ask))
                .font(PhoneFont.caption)
                .foregroundStyle(PhoneTheme.secondary)
                .accessibilityIdentifier("pending-ask-reason")
            HStack(spacing: PhoneTheme.space2) {
                Spacer(minLength: 0)
                if ask.status == .uncertain && session.contact == "in-reach" && outbox?.canQueueOffline == true {
                    Button {
                        retryingAskID = ask.id
                        Task {
                            defer { retryingAskID = nil }
                            try? await outbox?.retryUncertain(askID: ask.id)
                        }
                    } label: {
                        Text(String(localized: "outboxRetryButton", table: "Workspace"))
                            .font(PhoneFont.callout.weight(.medium))
                            .foregroundStyle(PhoneTheme.onAccent)
                            .padding(.horizontal, PhoneTheme.space3)
                            .frame(minWidth: 44, minHeight: 44)
                            .background(PhoneTheme.accent, in: RoundedRectangle(cornerRadius: PhoneTheme.controlRadius, style: .continuous))
                    }
                    .buttonStyle(.plain)
                    .disabled(retryingAskID == ask.id)
                    .accessibilityLabel(String(localized: "outboxRetryButton", table: "Workspace"))
                    .accessibilityIdentifier("retry-ask")
                }
                if case .refused = ask.status, onCopyToDraft != nil {
                    Button {
                        Task {
                            if let outbox, !outbox.isPurged,
                               let recovery = try? await outbox.recoverRefusedAskToDraft(askID: ask.id),
                               !outbox.isPurged {
                                onCopyToDraft?(recovery)
                            }
                        }
                    } label: {
                        Text(String(localized: "outboxCopyToDraftButton", table: "Workspace"))
                            .font(PhoneFont.callout.weight(.medium))
                            .foregroundStyle(PhoneTheme.text)
                            .padding(.horizontal, PhoneTheme.space3)
                            .frame(minWidth: 44, minHeight: 44)
                            .background(PhoneTheme.panel, in: RoundedRectangle(cornerRadius: PhoneTheme.controlRadius, style: .continuous))
                            .overlay { RoundedRectangle(cornerRadius: PhoneTheme.controlRadius, style: .continuous).strokeBorder(PhoneTheme.line) }
                    }
                    .buttonStyle(.plain)
                    .accessibilityLabel(String(localized: "outboxCopyToDraftButton", table: "Workspace"))
                    .accessibilityIdentifier("copy-ask")
                }
                Button {
                    discardConfirmAsk = ask
                } label: {
                    Text(String(localized: "outboxDiscardButton", table: "Workspace"))
                        .font(PhoneFont.callout.weight(.medium))
                        .foregroundStyle(isRefused ? PhoneTheme.danger : PhoneTheme.text)
                        .padding(.horizontal, PhoneTheme.space3)
                        .frame(minWidth: 44, minHeight: 44)
                        .background(PhoneTheme.panel, in: RoundedRectangle(cornerRadius: PhoneTheme.controlRadius, style: .continuous))
                        .overlay {
                            RoundedRectangle(cornerRadius: PhoneTheme.controlRadius, style: .continuous)
                                .strokeBorder(isRefused ? PhoneTheme.danger.opacity(0.6) : PhoneTheme.line)
                        }
                }
                .buttonStyle(.plain)
                .accessibilityLabel(String(localized: "outboxDiscardButton", table: "Workspace"))
                .accessibilityIdentifier("discard-ask")
            }
        }
        .padding(PhoneTheme.space3)
        .background(PhoneTheme.surface, in: RoundedRectangle(cornerRadius: PhoneTheme.controlRadius, style: .continuous))
        .overlay {
            RoundedRectangle(cornerRadius: PhoneTheme.controlRadius, style: .continuous)
                .strokeBorder(borderColor.opacity(0.75))
        }
    }

    private func pendingScopeTitle(_ scope: PhoneOutboxScope) -> String {
        switch scope {
        case .allProjects, .global:
            return String(localized: "outboxScopeGlobal", table: "Workspace")
        case .project(let id):
            return session.projectPills.projects.first(where: { $0.id == id })?.name ?? id
        }
    }

    private func pendingStatusTitle(_ status: PhoneOutboxAskStatus) -> String {
        switch status {
        case .queued:
            return String(localized: "outboxStatusQueued", table: "Workspace")
        case .uncertain:
            return String(localized: "outboxStatusUncertain", table: "Workspace")
        case .refused(.homeChanged):
            return String(localized: "outboxStatusNotSent", table: "Workspace")
        case .refused:
            return String(localized: "outboxStatusRefused", table: "Workspace")
        }
    }

    private func pendingExplanation(_ ask: PhoneOutboxAsk) -> String {
        let base: String = switch ask.status {
        case .queued:
            String(format: String(localized: "outboxQueuedHint", table: "Workspace"), session.mac.name)
        case .uncertain:
            String(localized: "outboxUncertainHint", table: "Workspace")
        case .refused(.expired):
            String(localized: "outboxRefusedExpired", table: "Workspace")
        case .refused(.revoked):
            String(localized: "outboxRefusedRevoked", table: "Workspace")
        case .refused(.homeChanged):
            String(format: String(localized: "outboxRefusedHomeChanged", table: "Workspace"), session.mac.name)
        case .refused(.superseded):
            String(localized: "outboxRefusedSuperseded", table: "Workspace")
        case .refused(.invalid):
            String(localized: "outboxRefusedInvalid", table: "Workspace")
        case .refused(.projectVanished):
            String(format: String(localized: "outboxRefusedProjectVanished", table: "Workspace"), session.mac.name)
        case .refused(.safeCode(let code)):
            String(format: String(localized: "outboxRefusedCode", table: "Workspace"), code)
        }
        guard case .refused = ask.status else { return base }
        return "\(base) \(copyDestinationHint(for: ask))"
    }

    private func copyDestinationHint(for ask: PhoneOutboxAsk) -> String {
        if outbox?.isProjectVerifiedMissing(for: ask) == true || ask.scope == .allProjects {
            return String(localized: "outboxCopyDestinationAllProjects", table: "Workspace")
        }
        switch ask.scope {
        case .allProjects:
            return String(localized: "outboxCopyDestinationAllProjects", table: "Workspace")
        case .global:
            return String(localized: "outboxCopyDestinationGlobal", table: "Workspace")
        case .project:
            return String(format: String(localized: "outboxCopyDestinationProject", table: "Workspace"), pendingScopeTitle(ask.scope))
        }
    }

    private func section<Rows: View>(_ title: String, id: String, @ViewBuilder rows: () -> Rows) -> some View {
        VStack(alignment: .leading, spacing: PhoneTheme.space2) {
            Text(title.uppercased()).font(PhoneFont.label).tracking(PhoneFont.labelTracking).foregroundStyle(PhoneTheme.muted)
                .accessibilityAddTraits(.isHeader)
            rows()
        }
        // A container keeps each tile's own identifier; without it the section's identifier replaces theirs.
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier("conversation-section-\(id)")
    }
}

/// Day and time words for the Conversation, in the phone's own formats.
enum PhoneConversationTime {
    static func day(_ at: Double) -> String {
        let date = Date(timeIntervalSince1970: at / 1000)
        if Calendar.current.isDateInToday(date) { return PhoneMessages.shellConversationToday() }
        if Calendar.current.isDateInYesterday(date) { return PhoneMessages.shellConversationYesterday() }
        return date.formatted(.dateTime.weekday(.wide).month(.wide).day().locale(PhoneFormats.locale))
    }

    static func time(_ at: Double) -> String { PhoneFormats.time(Date(timeIntervalSince1970: at / 1000)) }

    static func sameDay(_ a: Double, _ b: Double) -> Bool {
        Calendar.current.isDate(Date(timeIntervalSince1970: a / 1000), inSameDayAs: Date(timeIntervalSince1970: b / 1000))
    }

    /// The time alone today; the day and the time before.
    static func when(_ at: Double) -> String {
        Calendar.current.isDateInToday(Date(timeIntervalSince1970: at / 1000)) ? time(at) : "\(day(at)) \(time(at))"
    }
}

/// One round in Everything, as the desktop draws it: a day mark where the day changes, the time where the minute
/// changes, a card's tile before an act on it, the captain's words in the bubble and what came back under them.
private struct PhoneConversationRoundView: View {
    let round: PhoneConversationRound
    let before: PhoneConversationRound?
    let working: Bool
    let openCard: (String) -> Void
    @State private var showsReplaced = false

    var body: some View {
        let newDay = round.at > 0 && (before.map { !PhoneConversationTime.sameDay($0.at, round.at) } ?? true)
        let newTime = round.at > 0 && (newDay || PhoneConversationTime.time(before?.at ?? 0) != PhoneConversationTime.time(round.at))
        VStack(alignment: .leading, spacing: PhoneTheme.space2) {
            if newDay {
                HStack(spacing: PhoneTheme.space3) {
                    Rectangle().fill(PhoneTheme.line).frame(height: 1)
                    Text(PhoneConversationTime.day(round.at)).font(PhoneFont.mono).foregroundStyle(PhoneTheme.muted).fixedSize()
                    Rectangle().fill(PhoneTheme.line).frame(height: 1)
                }.padding(.vertical, PhoneTheme.space2).accessibilityAddTraits(.isHeader)
            }
            if newTime {
                Text(PhoneConversationTime.time(round.at)).font(PhoneFont.micro).foregroundStyle(PhoneTheme.muted)
                    .frame(maxWidth: .infinity)
            }
            if let card = round.card {
                PhoneConversationTile(id: card.id, title: card.title, presentation: card.presentation, taskKey: card.taskKey, open: openCard)
            }
            you
            if let answer = round.answer {
                mate(answer.text, problem: false, crewmate: answer.who == "crewmate")
            } else if let reply = round.reply {
                mate(reply.whole, problem: reply.problem == true, crewmate: false)
            } else if working {
                mate(nil, problem: false, crewmate: false)
            }
        }
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier("conversation-round-\(round.id)")
    }

    private var you: some View {
        // A message that sent only pictures or files shows its rows alone, as on the Mac; the strip keeps its cue.
        let rowsOnly = round.kind != .choice && round.shown.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
            && (round.sent != nil || !round.files.isEmpty)
        let words = round.kind == .choice ? PhoneMessages.shellConversationChose(label: round.you)
            : round.cue
        return BubbleColumn {
            VStack(alignment: .trailing, spacing: 4) {
                if round.through {
                    Text(PhoneMessages.shellLastTurnFromCommand(command: "infinitary-axi")).font(PhoneFont.micro).foregroundStyle(PhoneTheme.muted) // i18n-exempt: the command's own name
                }
                // A message taken back reads Reverted before its struck bubble, as on the strip and the Mac.
                HStack(alignment: .firstTextBaseline, spacing: 6) {
                    if round.takenBack {
                        Text(PhoneMessages.shellLastTurnReverted()).font(PhoneFont.caption).foregroundStyle(PhoneTheme.muted)
                            .fixedSize().accessibilityIdentifier("conversation-reverted")
                    }
                    if !rowsOnly {
                        Text(words).font(PhoneFont.callout).strikethrough(round.takenBack)
                            .foregroundStyle(round.takenBack ? PhoneTheme.muted : PhoneTheme.text).textSelection(.enabled)
                            .padding(.vertical, 6).padding(.horizontal, 12)
                            .background(PhoneTheme.text.opacity(round.takenBack ? 0.04 : 0.1), in: PhoneConversationBubble())
                            .accessibilityIdentifier("conversation-you")
                    }
                }
                PhoneSentRows(sent: round.sent, files: round.files)
                // A replacement folds the words it replaced under Edited. A DisclosureGroup is not used: it
                // starts unfolded in this list and lends its identifier to the words it folds.
                if let replaced = round.replaces {
                    Button { showsReplaced.toggle() } label: {
                        HStack(spacing: 4) {
                            Text(PhoneMessages.shellConversationEdited()).font(PhoneFont.micro)
                            Image(systemName: showsReplaced ? "chevron.up" : "chevron.down").font(PhoneFont.micro)
                        }.foregroundStyle(PhoneTheme.muted)
                    }.buttonStyle(.plain).accessibilityIdentifier("conversation-edited")
                    if showsReplaced {
                        Text(replaced.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty ? PhoneMessages.phoneComposerPictureOnly() : replaced)
                            .font(PhoneFont.caption).foregroundStyle(PhoneTheme.secondary).textSelection(.enabled)
                            .accessibilityIdentifier("conversation-replaced")
                    }
                }
            }
        }
    }

    private func mate(_ words: String?, problem: Bool, crewmate: Bool) -> some View {
        HStack(alignment: .firstTextBaseline, spacing: PhoneTheme.space2) {
            if crewmate {
                Text(PhoneMessages.shellConversationCrewmate()).font(PhoneFont.mono).foregroundStyle(PhoneTheme.muted)
            } else {
                MateMark(working: working).frame(width: 16, height: 16).alignmentGuide(.firstTextBaseline) { $0[.bottom] - 3 }
            }
            Text(words ?? PhoneMessages.phoneComposerWorking()).font(PhoneFont.callout)
                .foregroundStyle(words == nil ? PhoneTheme.muted : problem ? PhoneTheme.danger : PhoneTheme.text)
                .textSelection(.enabled).frame(maxWidth: .infinity, alignment: .leading)
                .accessibilityIdentifier("conversation-words")
        }
    }
}

/// The captain's bubble, its corner nearest the box tucked in, as on the strip.
struct PhoneConversationBubble: Shape {
    func path(in rect: CGRect) -> Path {
        UnevenRoundedRectangle(topLeadingRadius: 14, bottomLeadingRadius: 14, bottomTrailingRadius: 5, topTrailingRadius: 14).path(in: rect)
    }
}

/// A card the captain acted on, drawn small: its kind's chip, its title and its task's key; the tap opens it on Home.
struct PhoneConversationTile: View {
    let id: String
    let title: String
    let presentation: String
    let taskKey: String?
    let open: (String) -> Void

    var body: some View {
        Button { open(id) } label: {
            HStack(spacing: PhoneTheme.space2) {
                chip
                Text(title).font(PhoneFont.callout).foregroundStyle(PhoneTheme.text).lineLimit(2)
                    .frame(maxWidth: .infinity, alignment: .leading)
                if let taskKey { Text(taskKey).font(PhoneFont.mono).foregroundStyle(PhoneTheme.muted) }
            }
            .padding(.horizontal, PhoneTheme.space3).padding(.vertical, PhoneTheme.space2).frame(minHeight: 44)
            .overlay { RoundedRectangle(cornerRadius: PhoneTheme.controlRadius, style: .continuous).strokeBorder(PhoneTheme.line) }
            .contentShape(Rectangle())
        }.buttonStyle(.plain).accessibilityIdentifier("conversation-tile-\(id)")
    }

    private var chip: some View {
        let tone = presentation == "decision" ? PhoneTheme.accent : presentation == "attention" ? PhoneTheme.danger : PhoneTheme.muted
        let words = presentation == "decision" ? PhoneMessages.uiCardKindDecision()
            : presentation == "attention" ? PhoneMessages.uiCardKindAttention() : PhoneMessages.uiCardKindNote()
        return HStack(spacing: 4) {
            Circle().fill(tone).frame(width: 6, height: 6)
            Text(words).font(PhoneFont.micro).foregroundStyle(tone)
        }
        .padding(.horizontal, 6).padding(.vertical, 2)
        .overlay { Capsule().strokeBorder(tone.opacity(0.4)) }
        .fixedSize()
    }
}
