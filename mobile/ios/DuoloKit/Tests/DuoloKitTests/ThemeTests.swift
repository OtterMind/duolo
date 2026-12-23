import Foundation
import Testing

@testable import DuoloKit

/// Legacy desktop theme decoding: the cases in mobile/contract/wire.json (`theme`), shared with Android ThemeTest.
struct ThemeTests {
    let contract = try! Repo.json("mobile/contract/wire.json")["theme"]

    @Test func readsOnlyHexColors() {
        for pair in contract["hex"]["valid"].array {
            let (hex, rgb) = (pair.array[0].string, pair.array[1].string)
            #expect(PhoneTheme.rgb(hex) == UInt32(rgb, radix: 16), "\(hex)")
        }
        for bad in contract["hex"]["invalid"].array { #expect(PhoneTheme.rgb(bad.string) == nil, "\(bad.string)") }
    }

    @Test func legacyOverviewsRemainReadable() throws {
        func set(_ colors: JSONValue) -> [String: UInt32] {
            guard case .object(let entries) = colors else { return [:] }
            return entries.mapValues { PhoneTheme.rgb($0.string)! }
        }
        for c in contract["overviews"].array {
            let overview = try c["overview"].decoded(Overview.self)
            let colors = c["colors"]
            if colors == .null {
                #expect(overview.theme == nil)
            } else {
                let theme = try #require(overview.theme)
                #expect(theme.colors(dark: false) == set(colors["light"]))
                #expect(theme.colors(dark: true) == set(colors["dark"]))
            }
        }
    }
}
