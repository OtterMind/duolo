import DuoloKit
import Foundation
import MetricKit

/// Error reports (docs/error-reporting.md): the system hands over crashes of earlier runs, which wait in a file and go to
/// Duolo's developers. The App Store wants consent for that: the user gives it by signing in, where it says so
/// (`SignInAgreement`), or by turning it on in Settings.
extension AppModel {
    private static let enabledKey = "errorReports"
    /// Named as in 0.2.53, where the user agreed by answering a notice.
    private static let agreedKey = "errorReportsTold"

    func loadErrorReports() {
        let defaults = UserDefaults.standard
        errorReportsOn = defaults.object(forKey: Self.enabledKey) as? Bool ?? true
        errorReportsAgreed = defaults.bool(forKey: Self.agreedKey)
        crashes.start(errorReports)
    }

    /// Where reports go; nil with a server of the user's own.
    var errorReportsServer: URL? { homeServer.flatMap { ErrorReport.isOfficial($0) ? $0 : nil } }

    /// Either way what waited is forgotten: what happened while it was off is not sent once it is on again.
    func setErrorReports(_ on: Bool) {
        errorReportsOn = on
        UserDefaults.standard.set(on, forKey: Self.enabledKey)
        agreeToErrorReports()
        Task { await errorReports.clear() }
    }

    /// Whether they are sent once agreed to is `errorReportsOn`: turned off before, they stay off.
    func agreeToErrorReports() {
        errorReportsAgreed = true
        UserDefaults.standard.set(true, forKey: Self.agreedKey)
    }

    /// When the app comes to the front.
    func sendErrorReports() {
        #if !DEBUG
        guard errorReportsOn, errorReportsAgreed, let server = errorReportsServer else { return }
        Task {
            await errorReports.send(today: ErrorReport.day(.now)) { await ServerAPI(server: server).send(reports: $0) }
        }
        #endif
    }
}

/// Crashes from MetricKit, delivered at a later launch, on a thread of the system's.
final class CrashReceiver: NSObject, MXMetricManagerSubscriber, @unchecked Sendable {
    /// Set once, before it is subscribed.
    private var queue: ErrorReportQueue?

    func start(_ queue: ErrorReportQueue) {
        guard self.queue == nil else { return }
        self.queue = queue
        MXMetricManager.shared.add(self)
    }

    func didReceive(_ payloads: [MXDiagnosticPayload]) {
        guard let queue else { return }
        for payload in payloads {
            let day = ErrorReport.day(payload.timeStampEnd)
            for crash in payload.crashDiagnostics ?? [] {
                let record = ErrorReport.crash(
                    version: crash.applicationVersion, system: crash.metaData.osVersion, arch: crash.metaData.platformArchitecture,
                    signal: crash.signal?.intValue, exceptionType: crash.exceptionType?.intValue, callStacks: crash.callStackTree.jsonRepresentation())
                Task { await queue.add(record, day: day) }
            }
        }
    }
}
