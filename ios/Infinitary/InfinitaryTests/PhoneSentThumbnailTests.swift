import UIKit
import XCTest
@testable import Infinitary

/// A sent picture's row keeps it only at the tile's size (the review of the sent rows: a wide, shallow picture must fit
/// both the tile's height and its widest width, and a picture that cannot be drawn small is never kept whole).
@MainActor final class PhoneSentThumbnailTests: XCTestCase {
    /// A real PNG the size of a wide terminal capture: 3,000 by 120 pixels.
    private static let wide: Data = {
        let format = UIGraphicsImageRendererFormat()
        format.scale = 1
        let image = UIGraphicsImageRenderer(size: CGSize(width: 3_000, height: 120), format: format).image { context in
            UIColor.darkGray.setFill()
            context.fill(CGRect(x: 0, y: 0, width: 3_000, height: 120))
        }
        return image.pngData()!
    }()

    func testAWideShallowPictureFitsTheTileBothWays() throws {
        let small = try XCTUnwrap(PhoneSentPictureRow.small(Self.wide))
        let scale = max(UITraitCollection.current.displayScale, 1)
        let pixels = try XCTUnwrap(small.cgImage)
        // The tile is 60 points tall and at most 240 wide, so this picture fits by its width.
        XCTAssertLessThanOrEqual(CGFloat(pixels.width), (240 * scale).rounded(.up))
        XCTAssertLessThanOrEqual(CGFloat(pixels.height), (60 * scale).rounded(.up))
        XCTAssertGreaterThan(pixels.height, 0)
    }

    func testBytesThatAreNoPictureKeepNothing() {
        XCTAssertNil(PhoneSentPictureRow.small(Data("not a picture".utf8)))
    }
}
