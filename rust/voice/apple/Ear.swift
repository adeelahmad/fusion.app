// Apple's on-device speech recognition (SpeechAnalyzer and SpeechTranscriber, macOS and iOS 26 and later), for Rust:
// that API is for Swift only. The same file is built into `fusion` on the Mac (rust/voice/build.rs) and into the
// iPhone app. ADR-155.
//
// What's heard stays on this device: SpeechTranscriber has no version that sends sound to Apple, and nothing here uses
// the older SFSpeechRecognizer, which may. The one thing fetched is Apple's own model for a language, by the system.
//
// Sound comes in as 16 kHz mono floats and words go out as JSON the caller gives back to fusion_ear_free.
import AVFoundation
import Foundation
import Speech

private func text(_ value: Any) -> UnsafeMutablePointer<CChar>? {
    guard let data = try? JSONSerialization.data(withJSONObject: value) else { return strdup("{}") }
    return strdup(String(decoding: data, as: UTF8.self))
}

/// (outside `waiting`: Swift has no classes inside generic functions)
private final class Box<T>: @unchecked Sendable { var value: T? }

/// An async answer for a caller that waits (never one of Swift's own threads, and never the main one).
private func waiting<T: Sendable>(_ seconds: Double, _ work: @escaping @Sendable () async -> T) -> T? {
    let box = Box<T>()
    let done = DispatchSemaphore(value: 0)
    let task = Task.detached {
        box.value = await work()
        done.signal()
    }
    if done.wait(timeout: .now() + seconds) == .timedOut {
        task.cancel()
        return nil
    }
    return box.value
}

/// One thing being said: sound in as it comes, words out as they're understood.
private final class Ear: @unchecked Sendable {
    private let lock = NSLock()
    private var said = ""
    private var maybe = ""
    private var over = false
    private var wrong = ""
    private var feed: AsyncStream<[Float]>.Continuation?
    private var task: Task<Void, Never>?

    init(_ language: String) {
        let (sound, feed) = AsyncStream<[Float]>.makeStream()
        self.feed = feed
        guard #available(macOS 26.0, iOS 26.0, *) else {
            over = true
            wrong = "This system is older than Apple's speech recognition."
            return
        }
        task = Task.detached { [weak self] in
            var why = ""
            do {
                try await Ear.listen(sound, language) { [weak self] words, final in self?.heard(words, final) }
            } catch {
                why = error.localizedDescription
            }
            self?.finished(why)
        }
    }

    func add(_ samples: [Float]) { feed?.yield(samples) }
    func end() { feed?.finish() }

    func stop() {
        feed?.finish()
        task?.cancel()
    }

    private func heard(_ words: String, _ final: Bool) {
        lock.lock()
        defer { lock.unlock() }
        if final {
            said += words
            maybe = ""
        } else {
            maybe = words
        }
    }

    private func finished(_ why: String) {
        lock.lock()
        defer { lock.unlock() }
        over = true
        wrong = why
    }

    func state() -> [String: Any] {
        lock.lock()
        defer { lock.unlock() }
        return ["said": said, "maybe": maybe, "over": over, "wrong": wrong]
    }

    struct Wrong: LocalizedError {
        var errorDescription: String?
        init(_ s: String) { errorDescription = s }
    }

    @available(macOS 26.0, iOS 26.0, *)
    static func listen(_ sound: AsyncStream<[Float]>, _ language: String, _ heard: @escaping @Sendable (String, Bool) -> Void) async throws {
        guard let locale = await SpeechTranscriber.supportedLocale(equivalentTo: Locale(identifier: language)) else {
            throw Wrong("Apple doesn't hear \(language) on this device.")
        }
        let module = SpeechTranscriber(locale: locale, transcriptionOptions: [], reportingOptions: [.volatileResults, .fastResults], attributeOptions: [])
        guard let format = await SpeechAnalyzer.bestAvailableAudioFormat(compatibleWith: [module]),
              let plain = AVAudioFormat(commonFormat: .pcmFormatFloat32, sampleRate: 16000, channels: 1, interleaved: false),
              let converter = AVAudioConverter(from: plain, to: format) else {
            throw Wrong("Apple's model for \(language) isn't on this device yet.")
        }
        converter.primeMethod = .none
        let analyzer = SpeechAnalyzer(modules: [module], options: .init(priority: .userInitiated, modelRetention: .lingering))
        let (input, give) = AsyncStream<AnalyzerInput>.makeStream()
        let reading = Task {
            for try await r in module.results { heard(String(r.text.characters), r.isFinal) }
        }
        do {
            try await analyzer.start(inputSequence: input)
            for await samples in sound {
                try Task.checkCancellation()
                if let b = convert(samples, plain, format, converter) { give.yield(AnalyzerInput(buffer: b)) }
            }
            give.finish()
            try Task.checkCancellation()
            try await analyzer.finalizeAndFinishThroughEndOfInput()
            try await reading.value
        } catch {
            give.finish()
            reading.cancel()
            await analyzer.cancelAndFinishNow()
            throw error
        }
    }

    private static func convert(_ samples: [Float], _ from: AVAudioFormat, _ to: AVAudioFormat, _ c: AVAudioConverter) -> AVAudioPCMBuffer? {
        guard !samples.isEmpty,
              let a = AVAudioPCMBuffer(pcmFormat: from, frameCapacity: AVAudioFrameCount(samples.count)),
              let b = AVAudioPCMBuffer(pcmFormat: to, frameCapacity: AVAudioFrameCount(Double(samples.count) * to.sampleRate / from.sampleRate) + 64),
              let into = a.floatChannelData else { return nil }
        samples.withUnsafeBufferPointer { p in
            if let from = p.baseAddress { into[0].update(from: from, count: samples.count) }
        }
        a.frameLength = AVAudioFrameCount(samples.count)
        var given = false
        var wrong: NSError?
        c.convert(to: b, error: &wrong) { _, status in
            if given {
                status.pointee = .noDataNow
                return nil
            }
            given = true
            status.pointee = .haveData
            return a
        }
        return wrong == nil && b.frameLength > 0 ? b : nil
    }
}

/// {"can": [languages Apple hears on this device], "has": [those whose model is here]}, BCP-47. Waits.
@_cdecl("fusion_ear_languages")
public func fusion_ear_languages() -> UnsafeMutablePointer<CChar>? {
    guard #available(macOS 26.0, iOS 26.0, *), SpeechTranscriber.isAvailable else { return text(["can": [], "has": []]) }
    let found = waiting(5) {
        let can = await SpeechTranscriber.supportedLocales.map { $0.identifier(.bcp47) }
        let has = await SpeechTranscriber.installedLocales.map { $0.identifier(.bcp47) }
        return ["can": can.sorted(), "has": has.sorted()]
    }
    return text(found ?? ["can": [], "has": []])
}

/// Have the system fetch Apple's model for a language. Waits until it's here: "" or why not.
@_cdecl("fusion_ear_fetch")
public func fusion_ear_fetch(_ language: UnsafePointer<CChar>?) -> UnsafeMutablePointer<CChar>? {
    guard #available(macOS 26.0, iOS 26.0, *), let language else { return strdup("This system is older than Apple's speech recognition.") }
    let tag = String(cString: language)
    let why = waiting(900) { () async -> String in
        guard let locale = await SpeechTranscriber.supportedLocale(equivalentTo: Locale(identifier: tag)) else {
            return "Apple doesn't hear \(tag) on this device."
        }
        let module = SpeechTranscriber(locale: locale, transcriptionOptions: [], reportingOptions: [], attributeOptions: [])
        do {
            if await AssetInventory.status(forModules: [module]) == .installed { return "" }
            // (without its place reserved first, an install can wait for ever at 0%)
            _ = try? await AssetInventory.reserve(locale: locale)
            if await AssetInventory.status(forModules: [module]) == .installed { return "" }
            if let get = try await AssetInventory.assetInstallationRequest(supporting: [module]) {
                try await get.downloadAndInstall()
            }
            return ""
        } catch {
            return error.localizedDescription
        }
    }
    return strdup(why ?? "Apple's model took too long to arrive.")
}

/// Start hearing a language. Never waits; what goes wrong is in fusion_ear_words. Give it back to fusion_ear_close.
@_cdecl("fusion_ear_open")
public func fusion_ear_open(_ language: UnsafePointer<CChar>?) -> UnsafeMutableRawPointer? {
    guard let language else { return nil }
    return Unmanaged.passRetained(Ear(String(cString: language))).toOpaque()
}

/// 16 kHz mono samples from -1 to 1, copied.
@_cdecl("fusion_ear_add")
public func fusion_ear_add(_ ear: UnsafeMutableRawPointer?, _ samples: UnsafePointer<Float>?, _ count: Int) {
    guard let ear, let samples, count > 0 else { return }
    Unmanaged<Ear>.fromOpaque(ear).takeUnretainedValue().add(Array(UnsafeBufferPointer(start: samples, count: count)))
}

/// Nothing more is said: "over" turns true when the last words are in.
@_cdecl("fusion_ear_end")
public func fusion_ear_end(_ ear: UnsafeMutableRawPointer?) {
    guard let ear else { return }
    Unmanaged<Ear>.fromOpaque(ear).takeUnretainedValue().end()
}

/// {"said": settled words, "maybe": words that may still change, "over": done, "wrong": why it stopped}
@_cdecl("fusion_ear_words")
public func fusion_ear_words(_ ear: UnsafeMutableRawPointer?) -> UnsafeMutablePointer<CChar>? {
    guard let ear else { return strdup("{}") }
    return text(Unmanaged<Ear>.fromOpaque(ear).takeUnretainedValue().state())
}

@_cdecl("fusion_ear_close")
public func fusion_ear_close(_ ear: UnsafeMutableRawPointer?) {
    guard let ear else { return }
    let e = Unmanaged<Ear>.fromOpaque(ear)
    e.takeUnretainedValue().stop()
    e.release()
}

@_cdecl("fusion_ear_free")
public func fusion_ear_free(_ s: UnsafeMutablePointer<CChar>?) {
    free(s)
}
