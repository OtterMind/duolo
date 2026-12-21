import DuoloKit
import Foundation
import OSLog
import UIKit

/// Offering a newer app from the App Store (`appUpdate` in mobile/contract/behavior.json): the home server is asked once
/// a day while the app is in the foreground, and its answer is kept across launches.
extension AppModel {
    private static let latestKey = "appUpdateLatest"
    private static let askedKey = "appUpdateAskedAt"
    private static let answeredKey = "appUpdateAnswered"
    private static let dismissedKey = "appUpdateDismissed"

    /// This app's version, as the App Store knows it.
    static var installedVersion: String { Bundle.main.infoDictionary?["CFBundleShortVersionString"] as? String ?? "" }

    /// A newer version to offer in Settings, dismissed or not.
    var appUpdate: AppUpdate.Offer? {
        latestApps.flatMap { AppUpdate.offer(platform: "ios", fromPlay: false, installed: Self.installedVersion, latest: $0, dismissed: nil) }
    }

    /// A newer version to remind of over the tab bar: not one whose reminder was closed.
    var appUpdateReminder: AppUpdate.Offer? {
        latestApps.flatMap {
            AppUpdate.offer(platform: "ios", fromPlay: false, installed: Self.installedVersion, latest: $0, dismissed: dismissedAppUpdate)
        }
    }

    func loadAppUpdate() {
        let defaults = UserDefaults.standard
        latestApps = defaults.data(forKey: Self.latestKey).flatMap { try? JSONDecoder().decode(AppUpdate.Latest.self, from: $0) }
        dismissedAppUpdate = defaults.string(forKey: Self.dismissedKey)
    }

    /// Asks the home server for the newest apps when it is time to.
    func checkForAppUpdate() {
        guard appUpdateCheck == nil, let server = homeServer else { return }
        let defaults = UserDefaults.standard
        let now = Int64(Date().timeIntervalSince1970 * 1000)
        let asked = defaults.object(forKey: Self.askedKey) as? Int64
        guard AppUpdate.isDue(askedAt: asked, answered: defaults.bool(forKey: Self.answeredKey), now: now) else { return }
        appUpdateCheck = Task {
            defer { appUpdateCheck = nil }
            let answer: AppUpdate.Latest??
            do {
                answer = .some(try await ServerAPI(server: server).latestApps())
            } catch {
                Logger(subsystem: "io.duolo.app", category: "update").notice("no app update answer: \(String(describing: error), privacy: .public)")
                answer = nil
            }
            defaults.set(now, forKey: Self.askedKey)
            defaults.set(answer != nil, forKey: Self.answeredKey)
            guard let answer else { return }
            // A server without the route answered with nothing: keep what an earlier answer said.
            guard let latest = answer else { return }
            latestApps = latest
            defaults.set(try? JSONEncoder().encode(latest), forKey: Self.latestKey)
        }
    }

    /// Opens the App Store on the update.
    func openAppUpdate(_ offer: AppUpdate.Offer) {
        UIApplication.shared.open(offer.url)
    }

    /// Closes the reminder for this version; Settings still offers it.
    func dismissAppUpdate(_ offer: AppUpdate.Offer) {
        dismissedAppUpdate = offer.version
        UserDefaults.standard.set(offer.version, forKey: Self.dismissedKey)
    }
}
