// Keep AVFoundation's run loop in a helper. The parent sends text only over stdin.
import AVFoundation
import Foundation
import Synchronization

@main
final class Speech: NSObject, AVSpeechSynthesizerDelegate {
    private let file = Mutex<AVAudioFile?>(nil)
    private let rendering: Bool

    init(rendering: Bool) {
        self.rendering = rendering
    }

    static func main() {
        let args = CommandLine.arguments
        guard (2...3).contains(args.count),
              let text = String(data: FileHandle.standardInput.readDataToEndOfFile(), encoding: .utf8),
              !text.isEmpty else { exit(64) }
        let speaker = Speech(rendering: args.count == 3)
        let synthesizer = AVSpeechSynthesizer()
        let utterance = AVSpeechUtterance(string: text)
        if !args[1].isEmpty {
            guard let voice = AVSpeechSynthesisVoice(identifier: args[1]) else { exit(69) }
            utterance.voice = voice
        }
        synthesizer.delegate = speaker
        if args.count == 3 {
            let url = URL(fileURLWithPath: args[2])
            synthesizer.write(utterance) { speaker.write($0, to: url) }
            DispatchQueue.main.asyncAfter(deadline: .now() + 120) { exit(74) }
        } else {
            synthesizer.speak(utterance)
        }
        withExtendedLifetime((speaker, synthesizer)) { RunLoop.main.run() }
        exit(69)
    }

    private func write(_ buffer: AVAudioBuffer, to url: URL) {
        guard let pcm = buffer as? AVAudioPCMBuffer, pcm.frameLength > 0 else { return }
        do {
            try file.withLock { outputFile in
                if outputFile == nil {
                    guard let output = AVAudioFormat(commonFormat: .pcmFormatInt16,
                                                     sampleRate: pcm.format.sampleRate,
                                                     channels: pcm.format.channelCount,
                                                     interleaved: true) else { exit(74) }
                    outputFile = try AVAudioFile(forWriting: url, settings: output.settings,
                                                 commonFormat: pcm.format.commonFormat,
                                                 interleaved: pcm.format.isInterleaved)
                }
                try outputFile?.write(from: pcm)
            }
        } catch {
            exit(74)
        }
    }

    // Some macOS voices end with one sample, others with an empty buffer.
    // The delegate signals completion in both cases. Close the file to finalize RIFF sizes.
    func speechSynthesizer(_ synthesizer: AVSpeechSynthesizer, didFinish utterance: AVSpeechUtterance) {
        let success = file.withLock { outputFile in
            defer { outputFile = nil }
            return !rendering || (outputFile?.length ?? 0) > 0
        }
        exit(success ? 0 : 74)
    }

    func speechSynthesizer(_ synthesizer: AVSpeechSynthesizer, didCancel utterance: AVSpeechUtterance) {
        exit(69)
    }
}
