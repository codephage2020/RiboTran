// Standalone helper. All input arrives over stdin and is processed on the device.
import Foundation
import FoundationModels

// Command Line Tools include FoundationModels but may omit the @Generable plugin.
// Describe the same required fields explicitly so the helper works with either SDK.
@available(macOS 26.0, *)
enum ReadingFormat: String {
    case read, gloss

    func schema() throws -> GenerationSchema {
        let text = DynamicGenerationSchema(type: String.self)
        let meaning = self == .read
            ? "用一句简短的简体中文解释这个短语在原文中的实际含义。时间精度与原文一致，省略未提供的时段。限35字。"
            : "用简体中文说明这个短语在此处的意思。用一句自然口语释义，避免同义词堆砌和推测，限35字。"
        var properties: [DynamicGenerationSchema.Property] = [
            .init(name: "phrase", description: "Copy one idiom or key expression exactly from the source (1–5 words). If a selection is specified, quote exactly that selection.", schema: text),
            .init(name: "meaning", description: meaning, schema: text)
        ]
        if self == .read {
            properties.append(.init(name: "translation", description: "忠实翻译整段原文为自然的简体中文。只表达原文已有的信息，保留人称、疑问、否定、先后顺序、日期、数字及代码。省略解释和推测。", schema: text))
        }
        let root = DynamicGenerationSchema(name: self == .read ? "Reading" : "Gloss", properties: properties)
        return try GenerationSchema(root: root, dependencies: [])
    }

    func render(_ content: GeneratedContent) throws -> String {
        let phrase = try content.value(String.self, forProperty: "phrase")
        let meaning = try content.value(String.self, forProperty: "meaning")
        var result = phrase + "\n" + meaning.replacingOccurrences(of: "\n", with: " ")
        if self == .read {
            result += "\n" + (try content.value(String.self, forProperty: "translation"))
        }
        return result
    }
}

@main
struct LocalReader {
    static func emit(_ text: String) throws {
        let line = try JSONEncoder().encode(text)
        FileHandle.standardOutput.write(line + Data([10]))
    }

    static func main() async {
        guard #available(macOS 26.0, *), SystemLanguageModel.default.isAvailable else { exit(2) }
        if CommandLine.arguments.contains("--available") { return }
        if CommandLine.arguments.contains("--prewarm") {
            // prewarm() schedules work asynchronously. Keep this helper alive briefly
            // while the real request remains free to start in its own fresh session.
            let session = LanguageModelSession()
            session.prewarm()
            try? await Task.sleep(for: .seconds(2))
            withExtendedLifetime(session) {}
            return
        }
        do {
            let data = FileHandle.standardInput.readDataToEndOfFile()
            let task = try JSONDecoder().decode([String:String].self, from: data)
            guard let instructions = task["instructions"], let prompt = task["prompt"] else { exit(3) }
            let session = LanguageModelSession(instructions: instructions)
            #if compiler(>=6.4)
            let options = GenerationOptions(samplingMode: .greedy, maximumResponseTokens: 1200)
            #else
            let options = GenerationOptions(sampling: .greedy, maximumResponseTokens: 1200)
            #endif
            if let mode = task["mode"], let format = ReadingFormat(rawValue: mode) {
                let response = try await session.respond(to: prompt, schema: format.schema(), options: options)
                try emit(format.render(response.content))
            } else {
                for try await partial in session.streamResponse(to: prompt, options: options) {
                    try emit(partial.content)
                }
            }
        } catch {
            exit(4)
        }
    }
}
