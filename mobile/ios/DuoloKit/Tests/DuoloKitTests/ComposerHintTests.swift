import Foundation
import Testing

@testable import DuoloKit

/// The task page's rotating input hints and its next-step line, as the contract has them.
@Suite struct ComposerHintTests {
    let behavior = try! Repo.json("mobile/contract/behavior.json")

    @Test func ordersLikeTheContract() {
        #expect(behavior["composerHints"]["learnedAfter"].int == Int64(ComposerHint.learnedAfter))
        for c in behavior["composerHints"]["cases"].array {
            let hints = ComposerHint.order(
                working: c["working"].bool, changes: c["changes"].bool, terminal: c["terminal"].bool,
                handoff: c["handoff"].bool, images: c["images"].bool, deliver: c["deliver"].bool, learned: c["learned"].bool)
            #expect(hints.map(\.rawValue) == c["hints"].array.map(\.string), "\(c["name"].string)")
        }
    }

    @Test func nextStepLikeTheContract() {
        for c in behavior["nextStep"]["cases"].array {
            let shows = NextStep.shows(
                changes: c["changes"].bool, deliver: c["deliver"].bool, working: c["working"].bool,
                reviewing: c["reviewing"].bool, typing: c["typing"].bool, dismissed: c["dismissed"].bool)
            #expect(shows == c["out"].bool, "\(c["name"].string)")
        }
    }
}
