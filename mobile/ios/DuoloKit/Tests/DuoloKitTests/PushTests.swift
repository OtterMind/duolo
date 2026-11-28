import Foundation
import Testing

@testable import DuoloKit

/// 推送通知：解开电脑加密的内容、按契约里的样例显示。
@Suite struct PushTests {
    let crypto = try! Repo.json("mobile/contract/crypto.json")
    let behavior = try! Repo.json("mobile/contract/behavior.json")
    func data(_ v: JSONValue) -> Data { Data(base64Encoded: v.string)! }

    func keys(computer: String = "desktop-1", device: String = "phone-1") -> PushKeys {
        PushKeys(
            computer: computer, device: device, desktopKey: data(crypto["desktop"]["publicKey"]),
            privateKey: data(crypto["phone"]["privateKey"]), secret: data(crypto["secret"]), language: "en")
    }

    @Test func opensTheSealedNotice() throws {
        let m = crypto["messages"].array.first { $0["id"].string == "p-1" }!
        let notice = keys().open(id: "p-1", from: "desktop-1", body: m["body"].string)
        #expect(notice?.task == 3 && notice?.title == "Export orders as CSV")
        // 别的电脑、改过编号的、不是通知的都不显示。
        #expect(keys(computer: "desktop-2").open(id: "p-1", from: "desktop-1", body: m["body"].string) == nil)
        #expect(keys().open(id: "p-2", from: "desktop-1", body: m["body"].string) == nil)
        let result = crypto["messages"].array[1]
        #expect(keys().open(id: result["id"].string, from: "desktop-1", body: result["body"].string) == nil)
    }

    @Test func readsTheEnvelopeFromThePush() {
        let envelope = PushEnvelope(["aps": [String: Any](), "duolo": ["id": "p-1", "from": "desktop-1", "body": "x"]])
        #expect(envelope?.id == "p-1" && envelope?.from == "desktop-1")
        #expect(PushEnvelope(["aps": [String: Any]()]) == nil)
    }

    @Test func displaysLikeTheContract() throws {
        let t = Localizer(code: "en", directory: Repo.root.appending(path: "locales"))
        #expect(t.has(behavior["notifications"]["fallback"].string))
        for c in behavior["notifications"]["cases"].array {
            let shown = try c["notice"].decoded(Notice.self).display(t)
            #expect(shown.title == c["title"].string, "\(c["name"].string)")
            #expect(shown.body == c["body"].string, "\(c["name"].string)")
        }
    }
}
