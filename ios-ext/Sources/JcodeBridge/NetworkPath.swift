import Dispatch
import Network

public typealias NetworkPathCallback = @Sendable @convention(c) (Int32) -> Void

@MainActor private var pathMonitor: NWPathMonitor?
@MainActor private var lastUnavailable: Bool?

/// The app installs this at launch and on activation, and passes nil on background.
@MainActor @_cdecl("jcode_set_network_path_callback")
public func jcode_set_network_path_callback(_ callback: NetworkPathCallback?) {
    guard let callback else {
        let previous = pathMonitor
        pathMonitor = nil
        lastUnavailable = nil
        previous?.cancel()
        return
    }
    guard pathMonitor == nil else { return }
    let monitor = NWPathMonitor()
    pathMonitor = monitor
    // The initial currentPath is a placeholder. Wait for the first update,
    // and don't treat a path that merely requires a connection as offline.
    monitor.pathUpdateHandler = { [weak monitor] path in
        MainActor.assumeIsolated {
            guard let monitor, monitor === pathMonitor else { return }
            let unavailable = path.status == .unsatisfied
            guard unavailable != lastUnavailable else { return }
            lastUnavailable = unavailable
            callback(unavailable ? 1 : 0)
        }
    }
    monitor.start(queue: .main)
}
