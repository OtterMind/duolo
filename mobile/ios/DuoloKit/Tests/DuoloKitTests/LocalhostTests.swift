import Foundation
import Testing

@testable import DuoloKit

/// mobile/contract/localhost.json：和电脑、Android 用同一组样例。
@Suite struct LocalhostContract {
    let contract = try! Repo.json("mobile/contract/localhost.json")

    @Test func limitsMatchTheDesktop() {
        #expect(contract["limits"]["maxResponse"].int == Int64(Localhost.maxResponse))
        #expect(contract["limits"]["maxRequestBody"].int == Int64(Localhost.maxRequestBody))
    }

    @Test func requestsMatchTheDesktop() throws {
        for c in contract["wire"]["phone"].array {
            let json = c["json"]
            let request = LocalhostRequest(
                id: json["id"].string, at: json["at"].int!, target: LocalhostTarget(port: Int(json["port"].int!), path: json["path"].string), method: json["method"].string,
                headers: json["headers"].array.map { ($0.array[0].string, $0.array[1].string) }, body: Data(base64Encoded: json["body"].string)!)
            #expect(try JSONValue(encoding: request) == json, "\(c["name"].string)")
        }
    }

    @Test func responsesAreUnderstood() throws {
        let frames = try contract["wire"]["desktop"].array.map { LocalhostFrame.decode(try JSONEncoder().encode($0["json"]))! }
        #expect(frames[0].status == 200 && frames[0].headers?.count == 3 && frames[0].last == 1)
        #expect(frames[1].part == 1 && frames[1].status == nil)
        #expect(frames[2].error == "localhostUnreachable")
        // 别的消息不归这里。
        #expect(LocalhostFrame.decode(Data(#"{"v":1,"type":"sync"}"#.utf8)) == nil)
    }

    @Test func parsesLinksAndInput() {
        for (key, parse) in [("links", { LocalhostTarget(link: $0) }), ("inputs", { LocalhostTarget(input: $0) })] as [(String, (String) -> LocalhostTarget?)] {
            for c in contract[key].array {
                let got = parse(c["input"].string)
                let want = c["port"].int.map { LocalhostTarget(port: Int($0), path: c["path"].string) }
                #expect(got == want, "\(key): \(c["input"].string)")
            }
        }
        for c in contract["addresses"].array {
            let target = LocalhostTarget(port: Int(c["port"].int!), path: c["path"].string)
            #expect(target.url == c["url"].string && target.local == c["local"].string)
        }
    }

    @Test func findsLinksInText() {
        for c in contract["find"].array {
            #expect(LocalhostTarget.find(in: c["text"].string) == c["found"].array.map(\.string), "\(c["text"].string)")
        }
    }

    @Test func followsRedirectsOnlyOnThisComputer() {
        for c in contract["redirects"].array {
            let from = LocalhostTarget(port: Int(c["port"].int!), path: c["path"].string)
            let want = c["to"]["port"].int.map { LocalhostTarget(port: Int($0), path: c["to"]["path"].string) }
            #expect(from.redirect(c["location"].string) == want, "\(c["location"].string)")
        }
    }

    @Test func assemblesParts() throws {
        for c in contract["assembly"].array {
            var assembler = LocalhostAssembler()
            var result: (status: Int, headers: [(String, String)], body: Data)?
            var error: AppError?
            for frame in c["frames"].array {
                do {
                    if let done = try assembler.add(LocalhostFrame.decode(try JSONEncoder().encode(frame))!) { result = done }
                } catch let e as AppError { error = e }
            }
            let expect = c["expect"]
            if expect["pending"].bool {
                #expect(result == nil && error == nil, "\(c["name"].string)")
            } else if !expect["error"].string.isEmpty {
                #expect(error?.code == expect["error"].string, "\(c["name"].string)")
            } else {
                #expect(result?.status == Int(expect["status"].int!), "\(c["name"].string)")
                #expect(result?.headers.map { [$0.0, $0.1] } == expect["headers"].array.map { $0.array.map(\.string) })
                #expect(result?.body == Data(base64Encoded: expect["body"].string))
            }
        }
    }
}

@Suite(.timeLimit(.minutes(1))) struct LocalhostSync {
    /// 手机发出去的请求（transient，不进离线信箱）。
    private func requests(_ rig: Rig) -> [JSONValue] {
        rig.received.filter { $0["type"].string == "http_request" }
    }

    @Test func loadsAPageThroughTheComputerAndFollowsLocalRedirects() async throws {
        let rig = try Rig()
        try await rig.online()
        let load = Task { try await rig.engine.load(LocalhostTarget(port: 3000, path: "/")) }
        try await until("request") { !requests(rig).isEmpty }
        #expect(rig.relay.sent.contains { $0["type"].string == "send" && $0["transient"].bool })
        let first = requests(rig)[0]
        #expect(first["port"].int == 3000 && first["path"].string == "/" && first["method"].string == "GET")
        rig.desktop(#"{"v":1,"type":"http_response","id":"\#(first["id"].string)","part":0,"last":0,"status":302,"headers":[["location","/login"]],"body":""}"#)
        try await until("redirected request") { requests(rig).count == 2 }
        let second = requests(rig)[1]
        #expect(second["path"].string == "/login")
        let id = second["id"].string
        // 乱序到达。
        rig.desktop(#"{"v":1,"type":"http_response","id":"\#(id)","part":1,"last":1,"body":"SGk8L2gxPg=="}"#)
        rig.desktop(#"{"v":1,"type":"http_response","id":"\#(id)","part":0,"last":1,"status":200,"headers":[["content-type","text/html"]],"body":"PGgxPg=="}"#)
        let response = try await load.value
        #expect(response.status == 200 && String(decoding: response.body, as: UTF8.self) == "<h1>Hi</h1>")
        #expect(response.target.path == "/login" && response.mimeType == "text/html")
    }

    @Test func reportsErrorsFromTheComputerAndTheServer() async throws {
        let rig = try Rig()
        try await rig.online()
        let off = Task { try await rig.engine.load(LocalhostTarget(port: 3000, path: "/")) }
        try await until("request") { !requests(rig).isEmpty }
        rig.desktop(#"{"v":1,"type":"http_response","id":"\#(requests(rig)[0]["id"].string)","part":0,"last":0,"error":"localhostOff","body":""}"#)
        await #expect(throws: AppError("localhostOff")) { try await off.value }

        let offline = Task { try await rig.engine.load(LocalhostTarget(port: 3000, path: "/")) }
        try await until("second request") { requests(rig).count == 2 }
        let id = rig.relay.sent.filter { $0["type"].string == "send" }.last!["id"].string
        rig.relay.push(.object(["type": .string("error"), "code": .string("offline"), "id": .string(id)]))
        await #expect(throws: AppError.computerOffline) { try await offline.value }
    }

    @Test func refusesWhenTheComputerIsOffline() async throws {
        let rig = try Rig()
        await rig.engine.start()
        try await rig.hello(online: false)
        try await until("connected") { await rig.engine.link == .connected(computerOnline: false) }
        await #expect(throws: AppError.computerOffline) { try await rig.engine.load(LocalhostTarget(port: 3000, path: "/")) }
    }
}
