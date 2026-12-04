import Foundation
import Testing

@testable import DuoloKit

/// The computer's theme on the phone: the cases in mobile/contract/wire.json (`theme`), shared with Android ThemeTest.
struct ThemeTests {
    let contract = try! Repo.json("mobile/contract/wire.json")["theme"]

    @Test func readsOnlyHexColors() {
        for pair in contract["hex"]["valid"].array {
            let (hex, rgb) = (pair.array[0].string, pair.array[1].string)
            #expect(PhoneTheme.rgb(hex) == UInt32(rgb, radix: 16), "\(hex)")
        }
        for bad in contract["hex"]["invalid"].array { #expect(PhoneTheme.rgb(bad.string) == nil, "\(bad.string)") }
    }

    @Test func overviewThemesBecomeTheSameColorsAsOnAndroid() throws {
        func set(_ colors: JSONValue) -> [String: UInt32] {
            guard case .object(let entries) = colors else { return [:] }
            return entries.mapValues { PhoneTheme.rgb($0.string)! }
        }
        for c in contract["overviews"].array {
            let overview = try c["overview"].decoded(Overview.self)
            let expected: PhoneTheme.Colors? =
                c["colors"] == .null ? nil : PhoneTheme.Colors(light: set(c["colors"]["light"]), dark: set(c["colors"]["dark"]))
            #expect(PhoneTheme.colors(overview.theme, follow: c["follow"].bool) == expected, "\(c["name"].string)")
        }
    }
}
