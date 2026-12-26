import CoreBluetooth
import Foundation

/// kind: 0 Bluetooth state, 1 linked, 2 lost, 3 packet.
/// device: 0 ring, 1 left temple, 2 right temple.
/// For linked, the value is the largest single write. For state, it is the CBManagerState.
public typealias WearablesCallback =
    @Sendable @convention(c) (Int32, Int32, Int32, UnsafePointer<UInt8>?, Int32) -> Void

/// Finds and links one R1 ring and one G2 pair, and carries their bytes.
/// What the bytes mean is decided in Rust (`wearables.rs`).
/// The central manager runs on the main queue, so everything here does too.
@MainActor
final class Wearables: NSObject {
    static var shared: Wearables?

    private enum Device: Int32, CaseIterable { case ring, left, right }
    private struct Seen { let peripheral: CBPeripheral; let rssi: Int; let serial: String }

    private static let ringService = CBUUID(string: "BAE80001-4F05-4503-8E65-3AF1F7329D1F")
    private static let ringTouch = CBUUID(string: "BAE80011-4F05-4503-8E65-3AF1F7329D1F")
    private static let ringStatus = CBUUID(string: "BAE80013-4F05-4503-8E65-3AF1F7329D1F")
    private static let ringGlasses = CBUUID(string: "BAE80010-4F05-4503-8E65-3AF1F7329D1F")
    private static let ringCommand = CBUUID(string: "BAE80012-4F05-4503-8E65-3AF1F7329D1F")
    private static let templeNotify = CBUUID(string: "00002760-08C2-11E1-9073-0E8AC72E5402")
    private static let templeWrite = CBUUID(string: "00002760-08C2-11E1-9073-0E8AC72E5401")

    private let callback: WearablesCallback
    private var central: CBCentralManager?
    private var seen: [Device: [UUID: Seen]] = [:]
    private var links: [Device: CBPeripheral] = [:]
    private var ready: Set<Device> = []
    private var ports: [Device: [CBUUID: CBCharacteristic]] = [:]
    private var queue: [Device: [(CBUUID, Data)]] = [:]
    private var choosing = false

    init(_ callback: @escaping WearablesCallback) {
        self.callback = callback
        super.init()
        central = CBCentralManager(delegate: self, queue: .main)
    }

    func stop() {
        central?.stopScan()
        for peripheral in links.values { central?.cancelPeripheralConnection(peripheral) }
        central?.delegate = nil
        links = [:]
    }

    func write(_ device: Int32, _ port: Int32, _ data: Data) {
        guard let device = Device(rawValue: device), ready.contains(device) else { return }
        let id = port == 0 ? Self.ringGlasses : port == 1 ? Self.ringCommand : Self.templeWrite
        queue[device, default: []].append((id, data))
        flush(device)
    }

    private func flush(_ device: Device) {
        guard let peripheral = links[device] else { return }
        while peripheral.canSendWriteWithoutResponse, let (id, data) = queue[device]?.first {
            queue[device]?.removeFirst()
            guard let port = ports[device]?[id] else { continue }
            peripheral.writeValue(data, for: port, type: .withoutResponse)
        }
    }

    private func device(_ peripheral: CBPeripheral) -> Device? {
        links.first { $0.value.identifier == peripheral.identifier }?.key
    }

    private func key(_ device: Device) -> String { "jcode.wearable.\(device.rawValue)" }

    private func search() {
        guard let central, central.state == .poweredOn else { return }
        // A device linked before is asked for directly. iOS keeps that request
        // open until it is in range, with no scanning.
        for device in Device.allCases where links[device] == nil {
            guard let saved = UserDefaults.standard.string(forKey: key(device)),
                  let id = UUID(uuidString: saved),
                  let peripheral = central.retrievePeripherals(withIdentifiers: [id]).first
            else { continue }
            link(peripheral, as: device)
        }
        if Device.allCases.contains(where: { links[$0] == nil }) {
            central.scanForPeripherals(withServices: nil, options: [CBCentralManagerScanOptionAllowDuplicatesKey: true])
        } else {
            central.stopScan()
        }
    }

    private func link(_ peripheral: CBPeripheral, as device: Device) {
        links[device] = peripheral
        peripheral.delegate = self
        central?.connect(peripheral)
    }

    /// Someone else's ring or glasses may be nearby. After listening for a
    /// moment, take the strongest ring and the strongest matching temples.
    private func choose() {
        choosing = false
        if links[.ring] == nil, let ring = seen[.ring]?.values.max(by: { $0.rssi < $1.rssi }) {
            link(ring.peripheral, as: .ring)
        }
        if links[.left] == nil, links[.right] == nil {
            let rights = Dictionary((seen[.right] ?? [:]).values.map { ($0.serial, $0) }, uniquingKeysWith: { a, _ in a })
            let pairs = (seen[.left] ?? [:]).values.compactMap { left in rights[left.serial].map { (left, $0) } }
            if let (left, right) = pairs.max(by: { $0.0.rssi + $0.1.rssi < $1.0.rssi + $1.1.rssi }) {
                link(left.peripheral, as: .left)
                link(right.peripheral, as: .right)
            }
        }
        seen = [:]
        if Device.allCases.allSatisfy({ links[$0] != nil }) { central?.stopScan() }
    }

    private func found(_ peripheral: CBPeripheral, name: String, maker: Data?, rssi: Int) {
        // 127 means the strength is unknown.
        guard rssi < 0 else { return }
        let upper = name.uppercased()
        let device: Device
        var serial = ""
        if upper.hasPrefix("EVEN R1_") {
            device = .ring
        } else if upper.contains("G2"), upper.contains("_L_") || upper.contains("_R_") {
            device = upper.contains("_L_") ? .left : .right
            // Two bytes of company number, then the serial shared by both temples.
            guard let maker, maker.count >= 16 else { return }
            serial = String(decoding: maker.dropFirst(2).prefix(14), as: UTF8.self)
        } else {
            return
        }
        guard links[device] == nil else { return }
        seen[device, default: [:]][peripheral.identifier] = Seen(peripheral: peripheral, rssi: rssi, serial: serial)
        guard !choosing else { return }
        choosing = true
        DispatchQueue.main.asyncAfter(deadline: .now() + 4) { [weak self] in
            MainActor.assumeIsolated { self?.choose() }
        }
    }

    private func drop(_ peripheral: CBPeripheral) {
        guard let device = device(peripheral) else { return }
        ports[device] = nil
        queue[device] = nil
        if ready.remove(device) != nil { callback(2, device.rawValue, 0, nil, 0) }
        // Ask again at once. The request waits until the device is back.
        if central?.state == .poweredOn { central?.connect(peripheral) }
    }
}

extension Wearables: CBCentralManagerDelegate {
    nonisolated func centralManagerDidUpdateState(_ central: CBCentralManager) {
        let state = central.state
        MainActor.assumeIsolated {
            callback(0, 0, Int32(state.rawValue), nil, 0)
            if state == .poweredOn {
                search()
            } else {
                for device in ready { callback(2, device.rawValue, 0, nil, 0) }
                (ready, links, ports, queue, seen) = ([], [:], [:], [:], [:])
            }
        }
    }

    nonisolated func centralManager(_ central: CBCentralManager, didDiscover peripheral: CBPeripheral,
                                    advertisementData: [String: Any], rssi RSSI: NSNumber) {
        let name = advertisementData[CBAdvertisementDataLocalNameKey] as? String ?? peripheral.name ?? ""
        let maker = advertisementData[CBAdvertisementDataManufacturerDataKey] as? Data
        let rssi = RSSI.intValue
        MainActor.assumeIsolated { found(peripheral, name: name, maker: maker, rssi: rssi) }
    }

    nonisolated func centralManager(_ central: CBCentralManager, didConnect peripheral: CBPeripheral) {
        peripheral.discoverServices(nil)
    }

    nonisolated func centralManager(_ central: CBCentralManager, didFailToConnect peripheral: CBPeripheral, error: Error?) {
        MainActor.assumeIsolated {
            guard let device = device(peripheral) else { return }
            // A saved device that no longer answers should not block a new one.
            UserDefaults.standard.removeObject(forKey: key(device))
            links[device] = nil
            DispatchQueue.main.asyncAfter(deadline: .now() + 5) { [weak self] in
                MainActor.assumeIsolated { self?.search() }
            }
        }
    }

    nonisolated func centralManager(_ central: CBCentralManager, didDisconnectPeripheral peripheral: CBPeripheral, error: Error?) {
        MainActor.assumeIsolated { drop(peripheral) }
    }
}

extension Wearables: CBPeripheralDelegate {
    nonisolated func peripheral(_ peripheral: CBPeripheral, didDiscoverServices error: Error?) {
        for service in peripheral.services ?? [] { peripheral.discoverCharacteristics(nil, for: service) }
    }

    nonisolated func peripheral(_ peripheral: CBPeripheral, didDiscoverCharacteristicsFor service: CBService, error: Error?) {
        let found = service.characteristics ?? []
        MainActor.assumeIsolated {
            guard let device = device(peripheral) else { return }
            for port in found { ports[device, default: [:]][port.uuid] = port }
            // Touch first, then status, the order the ring stayed linked with.
            for id in [Self.ringTouch, Self.ringStatus, Self.templeNotify] {
                if let port = found.first(where: { $0.uuid == id }) { peripheral.setNotifyValue(true, for: port) }
            }
        }
    }

    nonisolated func peripheral(_ peripheral: CBPeripheral, didUpdateNotificationStateFor characteristic: CBCharacteristic, error: Error?) {
        let (id, on) = (characteristic.uuid, characteristic.isNotifying)
        MainActor.assumeIsolated {
            guard on, let device = device(peripheral), !ready.contains(device),
                  id == (device == .ring ? Self.ringStatus : Self.templeNotify) else { return }
            ready.insert(device)
            UserDefaults.standard.set(peripheral.identifier.uuidString, forKey: key(device))
            callback(1, device.rawValue, Int32(peripheral.maximumWriteValueLength(for: .withoutResponse)), nil, 0)
        }
    }

    nonisolated func peripheral(_ peripheral: CBPeripheral, didUpdateValueFor characteristic: CBCharacteristic, error: Error?) {
        guard error == nil, let value = characteristic.value else { return }
        MainActor.assumeIsolated {
            guard let device = device(peripheral) else { return }
            value.withUnsafeBytes { raw in
                callback(3, device.rawValue, 0, raw.bindMemory(to: UInt8.self).baseAddress, Int32(value.count))
            }
        }
    }

    nonisolated func peripheralIsReady(toSendWriteWithoutResponse peripheral: CBPeripheral) {
        MainActor.assumeIsolated {
            if let device = device(peripheral) { flush(device) }
        }
    }
}

/// Starts looking, which shows the Bluetooth permission prompt the first time.
/// Passing nil disconnects everything.
@MainActor @_cdecl("jcode_wearables_set_callback")
public func jcode_wearables_set_callback(_ callback: WearablesCallback?) {
    Wearables.shared?.stop()
    Wearables.shared = callback.map { Wearables($0) }
}

/// port: 0 ring as glasses, 1 ring command, 2 temple.
@MainActor @_cdecl("jcode_wearables_write")
public func jcode_wearables_write(_ device: Int32, _ port: Int32, _ bytes: UnsafePointer<UInt8>, _ count: Int32) {
    Wearables.shared?.write(device, port, Data(bytes: bytes, count: Int(count)))
}
