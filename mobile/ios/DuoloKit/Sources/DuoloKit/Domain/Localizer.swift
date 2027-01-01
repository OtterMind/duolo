import Foundation

/// The texts in every language, shared with the desktop: locales/*.json (docs/i18n.md). The app is packaged with those its
/// code names (mobile/scripts/phone-locales.mjs), so write keys out in full.
public struct Localizer: Sendable {
    /// 支持的语言，`name` 用该语言自己的写法。与 app/src/i18n/index.tsx 的 `LOCALES` 一致。
    public static let locales: [(code: String, name: String)] = [
        ("en", "English"), ("zh-CN", "简体中文"), ("zh-TW", "繁體中文"), ("ja", "日本語"), ("ko", "한국어"),
        ("es", "Español"), ("fr", "Français"), ("de", "Deutsch"), ("pt-BR", "Português (Brasil)"), ("ru", "Русский"),
        ("it", "Italiano"), ("tr", "Türkçe"), ("vi", "Tiếng Việt"), ("id", "Bahasa Indonesia"),
    ]

    public let code: String
    private let messages: [String: String]
    private let base: [String: String]

    /// `directory` 里是 `<code>.json`。
    public init(code: String, directory: URL) {
        func load(_ code: String) -> [String: String] {
            (try? Data(contentsOf: directory.appending(path: "\(code).json")))
                .flatMap { try? JSONDecoder().decode([String: String].self, from: $0) } ?? [:]
        }
        self.code = code
        base = load("en")
        messages = code == "en" ? base : load(code)
    }

    /// 系统的日期、数字按这个语言显示。
    public var locale: Locale {
        switch code {
        case "zh-CN": Locale(identifier: "zh-Hans")
        case "zh-TW": Locale(identifier: "zh-Hant")
        default: Locale(identifier: code)
        }
    }

    /// 找不到时退回英文，再找不到返回键名。`{name}` 换成 `vars` 里的值，`{name|file|files}` 换成这个数对应的词形。
    public func callAsFunction(_ key: String, _ vars: [String: String] = [:]) -> String {
        var text = messages[key] ?? base[key] ?? key
        for (name, value) in vars {
            while let open = text.range(of: "{\(name)|"), let close = text[open.upperBound...].firstIndex(of: "}") {
                let forms = text[open.upperBound..<close].split(separator: "|", omittingEmptySubsequences: false).map(String.init)
                text.replaceSubrange(open.lowerBound...close, with: Self.pluralForm(code, Int(value) ?? 0, forms))
            }
            text = text.replacingOccurrences(of: "{\(name)}", with: value)
        }
        return text
    }

    /// The word for `n`: `one|other`, or `one|few|many` in Russian. Same rule as the desktop's `plural_form` and Android.
    public static func pluralForm(_ code: String, _ n: Int, _ forms: [String]) -> String {
        guard let one = forms.first, let other = forms.last else { return "" }
        if code == "ru" && forms.count >= 3 {
            if n % 10 == 1 && n % 100 != 11 { return forms[0] }
            return (2...4).contains(n % 10) && !(12...14).contains(n % 100) ? forms[1] : forms[2]
        }
        // French and Portuguese count 0 as one too.
        let single = code == "fr" || code == "pt-BR" ? n <= 1 : n == 1
        return single ? one : other
    }

    public func has(_ key: String) -> Bool { base[key] != nil }

    /// Error codes whose desktop text names something (`{plugin}`, `{host}`) the phone is not sent, and the text to use
    /// instead (same as Android).
    private static let unnamed = [
        "pluginUnavailable": "pluginUnavailableUnnamed", "hostTooOld": "hostTooOldUnnamed",
        "findingNotFound": "findingNotFoundUnnamed", "pathExists": "pathExistsUnnamed",
    ]

    /// The text for an error code. A text naming something the computer didn't send (`params`: what it names, from
    /// `CommandResult.params`) uses its unnamed version (a plugin, a host).
    public func error(_ code: String, params: [String: String] = [:]) -> String {
        if !params.isEmpty, has("error.\(code)") { return self("error.\(code)", params) }
        if ["hostNotConnected", "hostDisconnected", "hostNotResponding"].contains(code) { return self("error.\(code)", ["host": self("mobile.remoteHost")]) }
        let key = "error.\(Self.unnamed[code] ?? code)"
        return has(key) ? self(key) : self("error.internal", ["message": code])
    }

    public func error(_ error: AppError) -> String { self.error(error.code, params: error.params) }

    /// 系统语言标签对应到支持的语言，规则与桌面端的 `match_locale` 一致。
    public static func match(_ tags: [String]) -> String {
        for raw in tags {
            let tag = raw.lowercased().replacingOccurrences(of: "_", with: "-")
            if tag.hasPrefix("zh") {
                return ["hant", "tw", "hk", "mo"].contains { tag.contains($0) } ? "zh-TW" : "zh-CN"
            }
            if tag.hasPrefix("pt") { return "pt-BR" }
            var lang = tag.split(separator: "-").first.map(String.init) ?? ""
            // 印尼语的旧代码。
            if lang == "in" { lang = "id" }
            if let hit = locales.first(where: { $0.code.lowercased() == lang }) { return hit.code }
        }
        return "en"
    }
}
