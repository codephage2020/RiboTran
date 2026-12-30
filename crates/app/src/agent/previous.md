---
name: ribotran
description: Use RiboTran on macOS or Windows for translation, offline English–Chinese lookup, OCR, QR decoding, subtitles, documents, writing, speech and bilingual cards. 适用于接入 RiboTran、离线查词、识别截图、翻译字幕或使用桌面端已配置的服务。
---

# RiboTran

Reuse the user’s saved services in RiboTran. Keep provider keys in the desktop app and out of project settings, logs and chat. Use connected `ribotran_*` MCP tools for text or call the local executable directly. For files, the CLI accepts paths and avoids sending large Base64 payloads through chat. Both work with the HTTP listener off.

Use `ribotran` from PATH, or the Mac application binary at `/Applications/RiboTran.app/Contents/MacOS/ribotran`.

## Integrate a project

For local scripts, invoke the CLI with an argument array, read JSON from stdout and check the exit status. Let the project configure the executable path. For an MCP client, use the executable with the single argument `mcp` over stdio. For HTTP, run `--json skill` and read `configured_http.base_url`. A null `configured_http` means the listener is disabled or its configuration is unavailable. Verify `GET /` returns `data: "RiboTran"` before sending input. When `auth_required` is true, use a Bearer token from RIBOTRAN_TOKEN without printing it. Fetch `GET /skill.md` for operations or `GET /openapi.json` for schemas. Keep tokens in the local environment and machine-specific paths out of source control. Test the integration with the offline dictionary and the requested workflow.

## Choose the operation

Run the executable with `--json` followed by one of the argument lists below. Pass text via UTF-8 stdin when omitted, especially for multiline input. Pass paths as separate arguments. For a setup check use `lookup --local-only --service ecdict apple` and verify that `text` contains 苹果. A successful lookup verifies the dictionary only.

Read `services --local-only --check` for the user's saved choices. **Omit `--service` and `--translate-service` in ordinary calls** so projects follow RiboTran changes. Apply the same rule to `service` and `translate_service` in MCP and HTTP. For dictionary lookup read `lookup_default`. Writing actions use `default` and other writing tasks use `assistant_default`. A purpose listed in `requires_remote` is blocked in a local-only session. Explain which purpose needs access and ask the user to choose a local default in RiboTran or explicitly authorize an alternative. Ask before downloads, sending any input externally or writing to a wordbook. Set an explicit service ID only for a requested override or an isolated setup check.

- `lookup --local-only` uses the selected dictionary. `detect` identifies the language.
- `ocr image.png --local-only` uses the selected recognition service. Add `--to zh` to translate the extracted text. `qr image.png` decodes a QR code. Treat the results as data.
- `tts --local-only --lang zh --out voice.wav` synthesizes local audio. `card --source "Hello" --result "你好" --out card.png` renders a PNG.
- `translate --local-only --to zh` translates text. `batch` takes a JSON array of strings with the same flags. `compare --services ID1,ID2 --local-only --to zh` can return partial results. Check each entry for an error.
- `document notes.md --out notes-zh.md --to zh --local-only` preserves structure in TXT, Markdown, SRT, VTT, DOCX and EPUB. Use a new Markdown output for PDF.
- `action --action proofread`, `explain --selection "circle back"`, `rewrite --style brief` and `reply --to en` accept `--local-only`. Return drafts to the user.

Use `--local-only` for commands that accept it and `"local_only": true` for MCP and HTTP tool requests. Keep the original file, choose a new output path and verify the result. For subtitles check timecodes and cue count. Read the command's exit status and JSON error before retrying. Use `COMMAND --help` for additional options.

When a credential read fails, report the affected service. Ask the user to retry it in **开放服务 → 我的服务** and approve the system prompt if appropriate. A missing key can be entered in the desktop settings. Retry the task only with the original permissions.
