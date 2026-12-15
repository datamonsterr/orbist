import InfinitaryKit
import SwiftUI

/// The empty-stage first-run greeting on iPhone and iPad (INF-9573; docs/first-launch.md):
/// matches the desktop greeting under the first mate character, with the four outcome starters
/// and the quieter kunchenguid/firstmate line. Tapping a starter puts its words at the start of
/// the message box without sending (`messageContext.draft`).
struct PhoneStageGreeting: View {
    let session: ReadOnlySession
    let pan: PanReading
    @Environment(PhoneMessageContext.self) private var messageContext

    private struct Starter: Identifiable {
        let id: String
        let label: String
        let words: String
    }

    private var starters: [Starter] {
        [
            Starter(id: "build", label: PhoneMessages.welcomeStarterBuild(), words: PhoneMessages.welcomeStarterBuildWords()),
            Starter(id: "folder", label: PhoneMessages.welcomeStarterFolder(), words: PhoneMessages.welcomeStarterFolderWords()),
            Starter(id: "clone", label: PhoneMessages.welcomeStarterClone(), words: PhoneMessages.welcomeStarterCloneWords()),
            Starter(id: "find", label: PhoneMessages.welcomeStarterFind(), words: PhoneMessages.welcomeStarterFindWords()),
        ]
    }

    var body: some View {
        ScrollView(.vertical, showsIndicators: false) {
            VStack(spacing: PhoneTheme.space3) {
                PhoneCrewScene(session: session, pan: pan)
                    .frame(maxWidth: .infinity)
                    .frame(height: 176)

                Text(PhoneMessages.welcomeGreetingTitle())
                    .font(PhoneFont.title)
                    .foregroundStyle(PhoneTheme.text)
                    .multilineTextAlignment(.center)
                    .accessibilityIdentifier("stage-greeting-title")

                Text(PhoneMessages.welcomeGreetingSub())
                    .font(PhoneFont.subheadline)
                    .foregroundStyle(PhoneTheme.secondary)
                    .multilineTextAlignment(.center)
                    .accessibilityIdentifier("stage-greeting-sub")

                Text(PhoneMessages.welcomeGreetingStartersLead())
                    .font(PhoneFont.caption)
                    .foregroundStyle(PhoneTheme.muted)
                    .multilineTextAlignment(.center)
                    .padding(.top, 4)
                    .accessibilityIdentifier("stage-greeting-lead")

                CenteredFlowRow(spacing: PhoneTheme.space2) {
                    ForEach(starters) { starter in
                        Button {
                            messageContext.draft = starter.words
                        } label: {
                            Text(starter.label)
                                .font(PhoneFont.summary.weight(.medium))
                                .foregroundStyle(PhoneTheme.text)
                                .padding(.horizontal, PhoneTheme.space3)
                                .padding(.vertical, PhoneTheme.space2)
                                .background(PhoneTheme.panel, in: RoundedRectangle(cornerRadius: PhoneTheme.controlRadius, style: .continuous))
                                .overlay(
                                    RoundedRectangle(cornerRadius: PhoneTheme.controlRadius, style: .continuous)
                                        .stroke(PhoneTheme.lineStrong, lineWidth: 1)
                                )
                        }
                        .buttonStyle(.plain)
                        .accessibilityIdentifier("stage-starter-\(starter.id)")
                    }
                }
                .frame(maxWidth: 540)

                Rectangle()
                    .fill(PhoneTheme.line)
                    .frame(maxWidth: 420, maxHeight: 1)
                    .padding(.top, 4)

                CenteredFlowRow(spacing: PhoneTheme.space2) {
                    Text(PhoneMessages.welcomeStarterFirstmateLead())
                        .font(PhoneFont.caption)
                        .foregroundStyle(PhoneTheme.muted)
                    Button {
                        messageContext.draft = PhoneMessages.welcomeStarterFirstmateWords()
                    } label: {
                        Text(PhoneMessages.welcomeStarterFirstmate())
                            .font(PhoneFont.caption.weight(.medium))
                            .foregroundStyle(PhoneTheme.secondary)
                            .padding(.horizontal, PhoneTheme.space2)
                            .padding(.vertical, 4)
                    }
                    .buttonStyle(.plain)
                    .accessibilityIdentifier("stage-starter-firstmate")
                }
                .frame(maxWidth: 540)
            }
            .frame(maxWidth: .infinity)
            .padding(.vertical, PhoneTheme.space4)
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier("stage-greeting")
    }
}

/// Wraps items across lines like `PhoneFlowRow`, centering each line inside the stage column.
private struct CenteredFlowRow: Layout {
    var spacing: CGFloat

    func sizeThatFits(proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) -> CGSize {
        let lines = arrange(width: proposal.width ?? .infinity, subviews)
        let width = lines.map(\.width).max() ?? 0
        let height = lines.map(\.height).reduce(0, +) + spacing * CGFloat(max(0, lines.count - 1))
        return CGSize(width: width, height: height)
    }

    func placeSubviews(in bounds: CGRect, proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) {
        var y = bounds.minY
        for line in arrange(width: bounds.width, subviews) {
            var x = bounds.minX + max(0, (bounds.width - line.width) / 2)
            for index in line.items {
                let size = subviews[index].sizeThatFits(.unspecified)
                subviews[index].place(at: CGPoint(x: x, y: y + (line.height - size.height) / 2), proposal: ProposedViewSize(size))
                x += size.width + spacing
            }
            y += line.height + spacing
        }
    }

    private struct Line { var items: [Int] = []; var width: CGFloat = 0; var height: CGFloat = 0 }
    private func arrange(width: CGFloat, _ subviews: Subviews) -> [Line] {
        var lines: [Line] = []
        var line = Line()
        for index in subviews.indices {
            let size = subviews[index].sizeThatFits(.unspecified)
            let next = line.items.isEmpty ? size.width : line.width + spacing + size.width
            if !line.items.isEmpty && next > width { lines.append(line); line = Line() }
            line.width = line.items.isEmpty ? size.width : line.width + spacing + size.width
            line.height = max(line.height, size.height)
            line.items.append(index)
        }
        if !line.items.isEmpty { lines.append(line) }
        return lines
    }
}
