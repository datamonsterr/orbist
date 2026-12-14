import InfinitaryKit
import SwiftUI

/// The colors the widget draws with: the record's palette for the base iOS draws the widget in, or the app's built-in
/// Dark and Light when the record carries none.
struct GlanceColors {
    let background, surface, line, text, secondary, muted, accent, hot, wire, wireDim: Color

    init(_ colors: PhoneGlance.Colors?, dark: Bool) {
        let shipped = dark ? PhoneGlance.Colors.shipped.dark : PhoneGlance.Colors.shipped.light
        let palette = colors.map { dark ? $0.dark : $0.light } ?? shipped
        // A color the record holds but cannot be read, such as one a later app writes differently, takes the built-in one.
        func color(_ path: KeyPath<PhoneGlance.Palette, String>) -> Color {
            Self.color(palette[keyPath: path]) ?? Self.color(shipped[keyPath: path]) ?? .gray
        }
        background = color(\.background); surface = color(\.surface); line = color(\.line); text = color(\.text)
        secondary = color(\.secondary); muted = color(\.muted); accent = color(\.accent); hot = color(\.hot)
        wire = color(\.wire); wireDim = color(\.wireDim)
    }

    /// `#rrggbbaa` as the app writes it.
    static func color(_ hex: String) -> Color? {
        guard hex.count == 9, hex.first == "#", let value = UInt32(hex.dropFirst(), radix: 16) else { return nil }
        func part(_ shift: UInt32) -> Double { Double((value >> shift) & 0xff) / 255 }
        return Color(.sRGB, red: part(24), green: part(16), blue: part(8), opacity: part(0))
    }
}

extension EnvironmentValues {
    @Entry var glanceColors = GlanceColors(nil, dark: true)
    /// Whether taps on the glance open Orbist. Check what's waiting turns it off: iOS draws nothing of an action's
    /// view that holds a `Link` or a `widgetURL`, so its medium view shows the same rows without them.
    @Entry var glanceOpens = true
}

/// A row that opens `url` from the widget and is a plain row where the glance opens nothing.
struct GlanceLink<Label: View>: View {
    let url: URL
    @ViewBuilder let label: Label
    @Environment(\.glanceOpens) private var opens

    var body: some View {
        if opens { Link(destination: url) { label } } else { label }
    }
}

/// The widget's tap target, left off where the glance opens nothing.
struct GlanceURL: ViewModifier {
    let url: URL
    @Environment(\.glanceOpens) private var opens

    func body(content: Content) -> some View {
        if opens { content.widgetURL(url) } else { content }
    }
}

/// The first mate as Home draws it at rest, a tesseract in its settled pose, still: a widget plays no motion. Each
/// working task stands beside it as one ember dot, at most six, as the crew stands around the first mate on Home.
struct GlanceFirstMate: View {
    let working: Int
    @Environment(\.glanceColors) private var colors

    var body: some View {
        Canvas { context, size in
            let side = min(size.width, size.height)
            let center = CGPoint(x: size.width / 2, y: size.height / 2)
            let points = Self.vertices.map { Self.project($0, center: center, radius: side * 0.27) }
            var near = Path(), far = Path()
            for i in 0..<16 { for j in (i + 1)..<16 where (i ^ j).nonzeroBitCount == 1 {
                // Edges along the fourth axis join the inner cube to the outer one and draw dim, as on Home.
                var edge = Path(); edge.move(to: points[i]); edge.addLine(to: points[j])
                if (i ^ j) == 8 { far.addPath(edge) } else { near.addPath(edge) }
            } }
            context.stroke(far, with: .color(colors.wireDim), lineWidth: 0.8)
            context.stroke(near, with: .color(colors.wire), lineWidth: 1)
            let crew = min(working, 6)
            for n in 0..<crew {
                let angle = -Double.pi / 2 + Double(n) * 2 * .pi / 6 + .pi / 6
                let dot = CGPoint(x: center.x + cos(angle) * side * 0.46, y: center.y + sin(angle) * side * 0.42)
                context.fill(Path(ellipseIn: CGRect(x: dot.x - 2.5, y: dot.y - 2.5, width: 5, height: 5)), with: .color(colors.hot))
            }
        }
        .accessibilityLabel(PhoneMessages.phoneCharacterFirstMate())
    }

    /// The sixteen corners of the unit tesseract, each coordinate ±1; bit k of the index sets axis k (x, y, z, w).
    static let vertices: [[Double]] = (0..<16).map { i in (0..<4).map { (i >> $0) & 1 == 1 ? 1 : -1 } }

    /// Home's settled pose (a 0.4 turn in x–w, 0.9 in y–z), seen in perspective from w and then from z.
    static func project(_ p: [Double], center: CGPoint, radius: Double) -> CGPoint {
        let a = 0.4, b = 0.9
        let x1 = p[0] * cos(a) - p[3] * sin(a), w1 = p[0] * sin(a) + p[3] * cos(a)
        let y1 = p[1] * cos(b) - p[2] * sin(b), z1 = p[1] * sin(b) + p[2] * cos(b)
        let k4 = 2.6 / (2.6 - w1 * 0.55), k3 = 3.4 / (3.4 - z1 * k4 * 0.5)
        return CGPoint(x: center.x + x1 * k4 * k3 * radius, y: center.y + y1 * k4 * k3 * radius)
    }
}
