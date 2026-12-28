// What Apple's speech does on this Mac, from a plain command-line program as `fusion serve` is: which languages it
// hears without the network, whether it asks for permission, how soon words come, and whether its voices give audio.
// Only made-up sentences spoken by the system's own voices are heard. Nothing opens the microphone.
//
//   swiftc -parse-as-library -O probe.swift -o probe && ./probe
import AVFoundation
import Foundation
import Speech

func say(_ s: String) { print(s); fflush(stdout) }
func ms(_ from: Date) -> Int { Int(Date().timeIntervalSince(from) * 1000) }

final class Speaker: NSObject {
    let synth = AVSpeechSynthesizer()
    func write(_ text: String, voice: AVSpeechSynthesisVoice?, to url: URL, done: @escaping (Int, Int, Double) -> Void) {
        let u = AVSpeechUtterance(string: text)
        u.voice = voice
        let began = Date()
        var first = -1
        var frames = 0
        var rate = 0.0
        var file: AVAudioFile?
        synth.write(u) { b in
            guard let b = b as? AVAudioPCMBuffer else { return }
            if b.frameLength == 0 {
                file = nil
                done(first, frames, rate)
                return
            }
            if first < 0 { first = ms(began) }
            rate = b.format.sampleRate
            frames += Int(b.frameLength)
            if file == nil {
                file = try? AVAudioFile(forWriting: url, settings: b.format.settings, commonFormat: b.format.commonFormat, interleaved: b.format.isInterleaved)
            }
            try? file?.write(from: b)
        }
    }
}

@main
struct Probe {
    static func main() async {
        let work = URL(fileURLWithPath: FileManager.default.currentDirectoryPath)
        say("macOS \(ProcessInfo.processInfo.operatingSystemVersionString)")
        for want in ["en", "ur", "pa", "hi"] {
            let v = AVSpeechSynthesisVoice.speechVoices().filter { $0.language.hasPrefix(want) }
            say("voices \(want): " + v.map { "\($0.name) [\($0.language) q\($0.quality.rawValue)]" }.joined(separator: ", "))
        }
        say("voice languages: " + Set(AVSpeechSynthesisVoice.speechVoices().map(\.language)).sorted().joined(separator: " "))

        let old = SFSpeechRecognizer.supportedLocales().sorted { $0.identifier < $1.identifier }
        say("SFSpeechRecognizer, all: " + old.map(\.identifier).joined(separator: " "))
        say("SFSpeechRecognizer, on this Mac: " + old.filter { SFSpeechRecognizer(locale: $0)?.supportsOnDeviceRecognition == true }.map(\.identifier).joined(separator: " "))
        say("SFSpeechRecognizer permission (not asked): \(SFSpeechRecognizer.authorizationStatus().rawValue)")

        guard #available(macOS 26.0, *) else { return say("older than macOS 26: no SpeechAnalyzer") }
        say("SpeechTranscriber available: \(SpeechTranscriber.isAvailable)")
        say("SpeechTranscriber can: " + (await SpeechTranscriber.supportedLocales).map(\.identifier).sorted().joined(separator: " "))
        say("SpeechTranscriber has: " + (await SpeechTranscriber.installedLocales).map(\.identifier).sorted().joined(separator: " "))
        say("DictationTranscriber can: " + (await DictationTranscriber.supportedLocales).map(\.identifier).sorted().joined(separator: " "))
        say("DictationTranscriber has: " + (await DictationTranscriber.installedLocales).map(\.identifier).sorted().joined(separator: " "))

        let text = "Please find the letter from the bank about the garden fence, and tell me who called on Tuesday."
        let url = work.appendingPathComponent("probe.caf")
        let speaker = Speaker()
        let got: (Int, Int, Double) = await withCheckedContinuation { c in
            var over = false
            DispatchQueue.main.async {
                speaker.write(text, voice: AVSpeechSynthesisVoice(language: "en-GB"), to: url) { a, b, r in
                    if !over { over = true; c.resume(returning: (a, b, r)) }
                }
                DispatchQueue.main.asyncAfter(deadline: .now() + 15) { if !over { over = true; c.resume(returning: (-1, 0, 0)) } }
            }
        }
        say("AVSpeechSynthesizer in a command line with a main loop: first audio \(got.0) ms, \(got.1) frames at \(got.2) Hz")
        var from = url
        if got.1 == 0 {
            from = work.appendingPathComponent("probe.aiff")
            let p = Process()
            p.executableURL = URL(fileURLWithPath: "/usr/bin/say")
            p.arguments = ["-o", from.path, text]
            try? p.run()
            p.waitUntilExit()
        }
        await hear(from, "en-GB", dictation: false)
        await hear(from, "en-GB", dictation: true)
    }

    @available(macOS 26.0, *)
    static func hear(_ url: URL, _ language: String, dictation: Bool) async {
        let name = dictation ? "DictationTranscriber" : "SpeechTranscriber"
        do {
            let want = Locale(identifier: language)
            let module: any SpeechModule
            var results: AsyncThrowingStream<(String, Bool), Error>
            if dictation {
                guard let l = await DictationTranscriber.supportedLocale(equivalentTo: want) else { return say("\(name): no \(language)") }
                let t = DictationTranscriber(locale: l, contentHints: [], transcriptionOptions: [.punctuation], reportingOptions: [.volatileResults], attributeOptions: [])
                module = t
                results = AsyncThrowingStream { c in Task { do { for try await r in t.results { c.yield((String(r.text.characters), r.isFinal)) }; c.finish() } catch { c.finish(throwing: error) } } }
            } else {
                guard let l = await SpeechTranscriber.supportedLocale(equivalentTo: want) else { return say("\(name): no \(language)") }
                let t = SpeechTranscriber(locale: l, transcriptionOptions: [], reportingOptions: [.volatileResults, .fastResults], attributeOptions: [])
                module = t
                results = AsyncThrowingStream { c in Task { do { for try await r in t.results { c.yield((String(r.text.characters), r.isFinal)) }; c.finish() } catch { c.finish(throwing: error) } } }
            }
            if let get = try await AssetInventory.assetInstallationRequest(supporting: [module]) {
                let began = Date()
                try await get.downloadAndInstall()
                say("\(name): Apple's \(language) model downloaded in \(ms(began)) ms")
            }
            guard let format = await SpeechAnalyzer.bestAvailableAudioFormat(compatibleWith: [module]) else { return say("\(name): no audio format") }
            say("\(name) takes \(format)")
            let file = try AVAudioFile(forReading: url)
            guard let whole = AVAudioPCMBuffer(pcmFormat: file.processingFormat, frameCapacity: AVAudioFrameCount(file.length)) else { return }
            try file.read(into: whole)
            guard let conv = AVAudioConverter(from: file.processingFormat, to: format) else { return }
            let (input, feed) = AsyncStream<AnalyzerInput>.makeStream()
            let analyzer = SpeechAnalyzer(modules: [module])
            try await analyzer.prepareToAnalyze(in: format)
            let began = Date()
            try await analyzer.start(inputSequence: input)
            let reading = Task {
                for try await (words, final) in results { say("  \(ms(began)) ms \(final ? "FINAL" : "so far"): \(words)") }
            }
            // as it would be spoken: a tenth of a second every tenth of a second
            let step = AVAudioFrameCount(file.processingFormat.sampleRate / 10)
            var at: AVAudioFramePosition = 0
            while at < file.length {
                file.framePosition = at
                guard let part = AVAudioPCMBuffer(pcmFormat: file.processingFormat, frameCapacity: step) else { break }
                try file.read(into: part, frameCount: step)
                if part.frameLength == 0 { break }
                at += AVAudioFramePosition(part.frameLength)
                guard let out = AVAudioPCMBuffer(pcmFormat: format, frameCapacity: 8192) else { break }
                var given = false
                var wrong: NSError?
                conv.convert(to: out, error: &wrong) { _, status in
                    if given { status.pointee = .noDataNow; return nil }
                    given = true
                    status.pointee = .haveData
                    return part
                }
                feed.yield(AnalyzerInput(buffer: out))
                try await Task.sleep(for: .milliseconds(100))
            }
            say("  \(ms(began)) ms: finished speaking")
            feed.finish()
            try await analyzer.finalizeAndFinishThroughEndOfInput()
            try await reading.value
            say("\(name): all heard \(ms(began)) ms after the start")
        } catch {
            say("\(name) failed: \(error)")
        }
    }
}
