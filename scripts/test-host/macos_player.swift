// The macOS test signals and an independent look at Core Audio, for macos_targets.py.
//
//   play STEP...    Plays steps in order, each printed as it starts:
//                     device=UID    use this output, not the default
//                     tone=HZ,SECS  a quiet sine
//                     loop=PATH     the PCM16 mono samples in a file, again and
//                                   again until the player is killed
//                     zero=SECS     run the output with digital silence
//                     rest=SECS     stop the output, as a quiet application does
//                     line=1        the same until a line arrives on stdin
//   state           Prints the default output, its volume and every tap and
//                   aggregate device this process can see, as JSON.
//   alone PROGRAM ARG...  Runs a program that answers for its own permissions, as
//                   one started by launchd does, instead of its terminal.
//   run PROGRAM ARG...  Runs a program as its parent, as a terminal does.
//   aggregate UID   Wraps an output in a public aggregate device until stdin
//                   closes, to stand for an output that can be unplugged.

import AudioToolbox
import CoreAudio
import Foundation

let rate = 48000.0
let amplitude = 0.02

func fail(_ message: String) -> Never {
    FileHandle.standardError.write(Data((message + "\n").utf8))
    exit(1)
}

func expect(_ status: OSStatus, _ what: String) {
    if status != noErr { fail("\(what): \(status)") }
}

func say(_ line: String) {
    print(line)
    fflush(stdout)
}

func address(
    _ selector: AudioObjectPropertySelector, _ scope: AudioObjectPropertyScope = kAudioObjectPropertyScopeGlobal
) -> AudioObjectPropertyAddress {
    AudioObjectPropertyAddress(mSelector: selector, mScope: scope, mElement: kAudioObjectPropertyElementMain)
}

func objects(_ selector: AudioObjectPropertySelector) -> [AudioObjectID] {
    let system = AudioObjectID(kAudioObjectSystemObject)
    var property = address(selector)
    var size: UInt32 = 0
    guard AudioObjectGetPropertyDataSize(system, &property, 0, nil, &size) == noErr else { return [] }
    var found = [AudioObjectID](repeating: 0, count: Int(size) / MemoryLayout<AudioObjectID>.size)
    guard AudioObjectGetPropertyData(system, &property, 0, nil, &size, &found) == noErr else { return [] }
    return found
}

func text(_ object: AudioObjectID, _ selector: AudioObjectPropertySelector) -> String {
    var property = address(selector)
    var value: Unmanaged<CFString>?
    var size = UInt32(MemoryLayout<Unmanaged<CFString>?>.size)
    guard AudioObjectGetPropertyData(object, &property, 0, nil, &size, &value) == noErr else { return "" }
    return value?.takeRetainedValue() as String? ?? ""
}

/// What the realtime callback plays now. Written between steps only.
final class Voice {
    var frequency = 0.0
    var phase = 0.0
    /// Played instead of the sine, if there are any.
    var samples: [Int16] = []
    var position = 0

    func next() -> Float {
        if !samples.isEmpty {
            defer { position = (position + 1) % samples.count }
            return Float(samples[position]) / 32768
        }
        defer { phase += 2 * .pi * frequency / rate }
        return frequency > 0 ? Float(sin(phase) * amplitude) : 0
    }
}

let voice = Voice()

func openQueue(_ device: String?) -> AudioQueueRef {
    var format = AudioStreamBasicDescription(
        mSampleRate: rate, mFormatID: kAudioFormatLinearPCM,
        mFormatFlags: kAudioFormatFlagIsFloat | kAudioFormatFlagIsPacked,
        mBytesPerPacket: 8, mFramesPerPacket: 1, mBytesPerFrame: 8, mChannelsPerFrame: 2,
        mBitsPerChannel: 32, mReserved: 0)
    var queue: AudioQueueRef?
    expect(
        AudioQueueNewOutput(
            &format,
            { context, queue, buffer in
                let voice = Unmanaged<Voice>.fromOpaque(context!).takeUnretainedValue()
                let samples = buffer.pointee.mAudioData.assumingMemoryBound(to: Float.self)
                let frames = Int(buffer.pointee.mAudioDataBytesCapacity) / 8
                for frame in 0..<frames {
                    let value = voice.next()
                    samples[frame * 2] = value
                    samples[frame * 2 + 1] = value
                }
                buffer.pointee.mAudioDataByteSize = UInt32(frames * 8)
                AudioQueueEnqueueBuffer(queue, buffer, 0, nil)
            }, Unmanaged.passUnretained(voice).toOpaque(), nil, nil, 0, &queue), "open an output")
    if let device {
        var uid = Unmanaged.passUnretained(device as CFString)
        expect(
            AudioQueueSetProperty(
                queue!, kAudioQueueProperty_CurrentDevice, &uid, UInt32(MemoryLayout.size(ofValue: uid))),
            "choose \(device)")
    }
    return queue!
}

func play(_ steps: [String]) {
    var device: String?
    for step in steps {
        let parts = step.split(separator: "=", maxSplits: 1).map(String.init)
        guard parts.count == 2 else { fail("unknown step \(step)") }
        let values = parts[1].split(separator: ",").compactMap { Double($0) }
        switch parts[0] {
        case "device":
            device = parts[1]
        case "rest":
            say(step)
            Thread.sleep(forTimeInterval: values[0])
        case "line":
            say(step)
            _ = readLine()
        case "tone", "zero", "loop":
            if parts[0] == "loop" {
                guard let data = FileManager.default.contents(atPath: parts[1]) else { fail("cannot read \(parts[1])") }
                voice.samples = data.withUnsafeBytes { Array($0.bindMemory(to: Int16.self)) }
            }
            voice.frequency = parts[0] == "tone" ? values[0] : 0
            voice.phase = 0
            let queue = openQueue(device)
            // Three buffers of 20 ms.
            for _ in 0..<3 {
                var buffer: AudioQueueBufferRef?
                expect(AudioQueueAllocateBuffer(queue, UInt32(rate * 0.02) * 8, &buffer), "allocate")
                let samples = buffer!.pointee.mAudioData.assumingMemoryBound(to: Float.self)
                let frames = Int(rate * 0.02)
                for frame in 0..<frames {
                    let value = voice.next()
                    samples[frame * 2] = value
                    samples[frame * 2 + 1] = value
                }
                buffer!.pointee.mAudioDataByteSize = UInt32(frames * 8)
                expect(AudioQueueEnqueueBuffer(queue, buffer!, 0, nil), "enqueue")
            }
            expect(AudioQueueStart(queue, nil), "start")
            say(step)
            Thread.sleep(forTimeInterval: values.last ?? .infinity)
            AudioQueueDispose(queue, true)
        default:
            fail("unknown step \(step)")
        }
    }
}

func state() {
    let output = objects(kAudioHardwarePropertyDefaultOutputDevice).first ?? 0
    var volume: Float32 = -1
    var size = UInt32(MemoryLayout<Float32>.size)
    var property = address(kAudioHardwareServiceDeviceProperty_VirtualMainVolume, kAudioDevicePropertyScopeOutput)
    AudioObjectGetPropertyData(output, &property, 0, nil, &size, &volume)
    let devices = objects(kAudioHardwarePropertyDevices)
    let aggregates = devices.filter { device in
        var transport: UInt32 = 0
        var size = UInt32(MemoryLayout<UInt32>.size)
        var property = address(kAudioDevicePropertyTransportType)
        AudioObjectGetPropertyData(device, &property, 0, nil, &size, &transport)
        return transport == kAudioDeviceTransportTypeAggregate
    }
    let report: [String: Any] = [
        "defaultOutput": text(output, kAudioDevicePropertyDeviceUID),
        "volume": Double(volume),
        "taps": objects(kAudioHardwarePropertyTapList).map { text($0, kAudioTapPropertyUID) },
        "aggregates": aggregates.map { text($0, kAudioDevicePropertyDeviceUID) },
        "devices": devices.count,
    ]
    say(String(data: try! JSONSerialization.data(withJSONObject: report, options: .sortedKeys), encoding: .utf8)!)
}

func aggregate(_ uid: String) {
    let own = "hear-test-aggregate"
    let description: [String: Any] = [
        kAudioAggregateDeviceNameKey: "hear test output",
        kAudioAggregateDeviceUIDKey: own,
        kAudioAggregateDeviceSubDeviceListKey: [[kAudioSubDeviceUIDKey: uid]],
        kAudioAggregateDeviceMainSubDeviceKey: uid,
    ]
    var device: AudioObjectID = 0
    expect(AudioHardwareCreateAggregateDevice(description as CFDictionary, &device), "create the aggregate")
    signal(SIGTERM, SIG_IGN)
    signal(SIGINT, SIG_IGN)
    say(own)
    _ = readLine()
    expect(AudioHardwareDestroyAggregateDevice(device), "destroy the aggregate")
    say("gone")
}

func run(_ command: [String]) -> Never {
    let child = Process()
    child.executableURL = URL(fileURLWithPath: command[0])
    child.arguments = Array(command.dropFirst())
    do { try child.run() } catch { fail("\(error)") }
    child.waitUntilExit()
    exit(child.terminationStatus)
}

func alone(_ command: [String]) -> Never {
    typealias Disclaim = @convention(c) (UnsafeMutablePointer<posix_spawnattr_t?>, Int32) -> Int32
    guard let symbol = dlsym(UnsafeMutableRawPointer(bitPattern: -2), "responsibility_spawnattrs_setdisclaim")
    else { fail("this macOS cannot start a program alone") }
    var attributes: posix_spawnattr_t?
    posix_spawnattr_init(&attributes)
    // Replaces this process, so signals and the exit status are the program's.
    posix_spawnattr_setflags(&attributes, Int16(POSIX_SPAWN_SETEXEC))
    expect(unsafeBitCast(symbol, to: Disclaim.self)(&attributes, 1), "disclaim")
    let argv = command.map { strdup($0) } + [nil]
    expect(posix_spawn(nil, command[0], nil, &attributes, argv, environ), "start \(command[0])")
    exit(1)
}

let arguments = Array(CommandLine.arguments.dropFirst())
switch arguments.first {
case "play": play(Array(arguments.dropFirst()))
case "state": state()
case "run" where arguments.count > 1: run(Array(arguments.dropFirst()))
case "alone" where arguments.count > 1: alone(Array(arguments.dropFirst()))
case "aggregate" where arguments.count == 2: aggregate(arguments[1])
default: fail("usage: play STEP... | state | run PROGRAM ARG... | alone PROGRAM ARG... | aggregate UID")
}
