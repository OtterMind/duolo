import Foundation
import Testing

@testable import DuoloKit

struct ThemeTests {
    @Test func readsOnlyHexColors() {
        #expect(PhoneTheme.rgb("#07c160") == 0x07C160 && PhoneTheme.rgb("#FFFFFF") == 0xFFFFFF)
        for bad in ["07c160", "#07c16", "#07c1600", "#07c16g", "#+7c160", "#１２３４５６", "#١٢٣٤٥٦", "red", ""] { #expect(PhoneTheme.rgb(bad) == nil, "\(bad)") }
    }

    @Test func picksTheSetForTheAppearance() {
        let theme = PhoneTheme(light: ["bg": "#ffffff", "text": "oops"], dark: ["bg": "#000000"])
        #expect(theme.colors(dark: false) == ["bg": 0xFFFFFF])
        #expect(theme.colors(dark: true) == ["bg": 0x000000])
    }

    @Test func followsTheComputerOnlyWhenAsked() {
        let theme = PhoneTheme(light: ["green": "#00ff00"], dark: ["green": "#008800"])
        #expect(PhoneTheme.colors(theme, follow: true) == PhoneTheme.Colors(light: ["green": 0x00FF00], dark: ["green": 0x008800]))
        #expect(PhoneTheme.colors(theme, follow: false) == nil)
        #expect(PhoneTheme.colors(nil, follow: true) == nil)
    }

    @Test func aBrokenThemeDoesNotBreakTheOverview() throws {
        let json = ##"{"rev": 1, "theme": {"light": 3, "dark": {"bg": "#101010", "text": 7}}}"##
        let o = try JSONDecoder().decode(Overview.self, from: Data(json.utf8))
        #expect(o.theme?.light == [:] && o.theme?.colors(dark: true) == ["bg": 0x101010])
        let missing = try JSONDecoder().decode(Overview.self, from: Data(#"{"rev": 1}"#.utf8))
        #expect(missing.theme == nil)
    }
}
