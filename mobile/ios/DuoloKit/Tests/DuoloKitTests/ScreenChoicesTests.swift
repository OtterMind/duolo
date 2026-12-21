import Foundation
import Testing

@testable import DuoloKit

/// The question and options read off a terminal's screen, as the contract has them (the same on Android).
@Suite struct ScreenChoicesTests {
    let behavior = try! Repo.json("mobile/contract/behavior.json")

    @Test func readsLikeTheContract() {
        for c in behavior["screenChoices"]["cases"].array {
            let got = ScreenChoices(screen: c["screen"].string)
            let options = c["options"].array.map {
                ScreenChoices.Option(
                    key: $0["key"].string, text: $0["text"].string, detail: $0["detail"].array.map(\.string), current: $0["current"].bool)
            }
            #expect(got.question == c["question"].array.map(\.string), "\(c["name"].string)")
            #expect(got.options == options, "\(c["name"].string)")
            #expect(got.footer == c["footer"].array.map(\.string), "\(c["name"].string)")
        }
    }
}
