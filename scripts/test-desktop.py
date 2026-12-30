"""Exercise the packaged macOS app with a temporary home and a loopback translator."""

import argparse
import base64
import io
import json
import os
import socket
import statistics
import subprocess
import tempfile
import threading
import time
import wave
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from urllib.error import HTTPError
from urllib.parse import parse_qs, urlencode, urlsplit
from urllib.request import ProxyHandler, Request, build_opener

BUILD = (Path(__file__).resolve().parents[1] / os.environ.get("RIBOTRAN_BUILD_DIR", "build")).resolve()
SAMPLES = Path(__file__).resolve().parents[1] / "tests/ocr"
APP = BUILD / "RiboTran.app/Contents/MacOS/ribotran"
# The test servers are always loopback, including on machines with an HTTP proxy.
urlopen = build_opener(ProxyHandler({})).open
TOOLS = {"ribotran_" + name for name in (
    "services", "translate", "translate_batch", "ocr", "ocr_translate", "tts",
    "detect", "lookup", "compare", "action", "explain", "rewrite", "reply",
    "document_translate", "qr", "card",
)}
PNG = b"\x89PNG\r\n\x1a\n"


class Translator(BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def do_GET(self):
        if self.path == "/api/tags":
            self.reply({"models": [{"name": "qwen3:0.6b"}, {"name": "qwen3:1.7b"}]})
            return
        text = parse_qs(urlsplit(self.path).query)["q"][0]
        self.server.seen.append(text)
        self.reply([[[self.server.answers.get(text, f"译文 {text}")]]])

    def do_POST(self):
        request = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        if self.path == "/anki":
            assert request["action"] in ("createDeck", "addNote")
            self.server.anki.append(request)
            self.reply({"result": 1, "error": None})
            return
        if self.path == "/api/chat":
            assert request["model"] in ("qwen3:0.6b", "qwen3:1.7b")
            assert request["think"] is False and "Authorization" not in self.headers
            self.server.chats.append(request)
            if not request["stream"]:
                self.reply({"message": {"content": "早上好。"}, "done": True})
                return
            output = "Please send the report."
            if "format" in request:
                assert "meaning" in request["format"]["required"]
                output = json.dumps({"meaning": "提前通知"})
            self.reply({"message": {"content": output}, "done": True, "done_reason": "stop"})
            return
        assert request["model"] == "test-model"
        self.server.models.append(request)
        self.reply({"choices": [{"message": {"content": "你好"}}]})

    def reply(self, value):
        body = json.dumps(value).encode()
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)


def check_audio(data):
    with wave.open(io.BytesIO(data), "rb") as audio:
        assert audio.getnframes() > 100 and audio.getframerate() >= 8000
        assert any(audio.readframes(audio.getnframes()))


def check_invoice(text, cli_text):
    # Check cells in context. Having every price somewhere on the page
    # cannot detect a shifted column or a price attached to a different item.
    expected = json.loads((SAMPLES / "invoice-table.json").read_text())["lines"]
    rows = [line.split("\t") for line in text.splitlines() if "\t" in line]
    assert len(rows) == 15 and all(len(row) == 5 for row in rows), rows
    assert rows == [line.split("\t") for line in expected if "\t" in line], rows
    assert text == cli_text, "Invoice differs from the checked CLI output"


def check_mcp(env, image, fixture, cli_invoice):
    # A client can start its own server before the desktop listener exists.
    def rpc(allow_remote, *requests, modern=False, collection=False):
        client = {"name": "desktop-test", "version": "1"}
        if modern:
            messages = [{"jsonrpc": "2.0", "id": 1, "method": "server/discover"}]
        else:
            params = {"protocolVersion": "2025-11-25", "capabilities": {}, "clientInfo": client}
            messages = [{"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": params},
                        {"jsonrpc": "2.0", "method": "notifications/initialized"}]
        messages.append({"jsonrpc": "2.0", "id": 2, "method": "tools/list"})
        for i, (name, arguments) in enumerate(requests, start=3):
            messages.append({"jsonrpc": "2.0", "id": i, "method": "tools/call",
                             "params": {"name": "ribotran_" + name, "arguments": arguments}})
        if modern:
            for message in messages:
                message.setdefault("params", {})["_meta"] = {
                    "io.modelcontextprotocol/protocolVersion": "2026-07-28",
                    "io.modelcontextprotocol/clientInfo": client,
                    "io.modelcontextprotocol/clientCapabilities": {},
                }
        data = "".join(json.dumps(msg) + "\n" for msg in messages)
        command = [APP, "mcp"] + (["--allow-remote"] if allow_remote else [])
        if collection:
            command.append("--allow-collection")
        result = subprocess.run(command, input=data, text=True, capture_output=True,
                                env=env, timeout=60, check=True)
        replies = [json.loads(line) for line in result.stdout.splitlines()]
        assert [r["id"] for r in replies] == list(range(1, len(requests) + 3))
        tools = replies[1]["result"]["tools"]
        assert {t["name"] for t in tools} == TOOLS | ({"ribotran_collect"} if collection else set())
        assert all(t["annotations"]["readOnlyHint"] == (t["name"] in TOOLS) for t in tools)
        if modern:
            assert all(r["result"]["resultType"] == "complete" for r in replies)
            for reply in replies[:2]:
                assert reply["result"]["cacheScope"] == "private"
                assert reply["result"]["ttlMs"] >= 0
        else:
            assert replies[0]["result"]["protocolVersion"] == "2025-11-25"
        return [reply["result"] for reply in replies[2:]]

    sensitive = {"text": "kept local", "service": "google", "local_only": False}
    listing, blocked, batch, ocr, native, wav = rpc(
        False, ("services", {}), ("translate", sensitive),
        ("translate_batch", {"texts": ["apple", "", "apple"], "to": "zh", "service": "ecdict"}),
        ("ocr", {"image_base64": image}),
        ("ocr", {"image_base64": image, "service": "system"}),
        ("tts", {"text": "Hello world.", "lang": "en", "service": "system"}), modern=True)
    assert listing["structuredContent"]["local_only"] is True
    assert "google" not in str(listing)
    assert blocked["isError"] and "kept local" not in fixture.seen
    values = batch["structuredContent"]["texts"]
    assert "苹果" in values[0] and values[0] == values[2] and values[1] == ""
    assert "你好" in ocr["structuredContent"]["text"]
    check_native_card(native["structuredContent"]["text"], "你好")
    invoice = base64.b64encode((SAMPLES / "invoice-table.png").read_bytes()).decode()
    start = len(fixture.seen)
    page, forbidden = rpc(
        False, ("ocr", {"image_base64": invoice}),
        ("ocr_translate", {"image_base64": invoice, "translate_service": "google", "to": "zh"}))
    check_invoice(page["structuredContent"]["text"], cli_invoice)
    assert forbidden["isError"] and len(fixture.seen) == start
    audio = wav["content"][0]
    assert audio["type"] == "audio" and audio["mimeType"] == "audio/wav"
    check_audio(base64.b64decode(audio["data"], validate=True))
    remote, local = rpc(True, ("translate", {"text": "agent", "to": "zh"}),
                        ("translate", {**sensitive, "local_only": True}))
    assert remote["structuredContent"]["text"] == "译文 agent"
    assert local["isError"] and "kept local" not in fixture.seen
    detected, word, variants, edited, note, rewrite, reply, doc, qr, picture = rpc(
        False, ("detect", {"text": "This is an English sentence."}), ("lookup", {"text": "apple"}),
        ("compare", {"services": ["ecdict", "qwen3"], "text": "apple", "to": "zh"}),
        ("action", {"text": "Send report.", "action": "proofread"}),
        ("explain", {"text": "Give me a heads-up.", "selection": "heads-up"}),
        ("rewrite", {"text": "I would just like you to please send me the report.", "to": "en"}),
        ("reply", {"text": "details", "to": "en"}),
        ("document_translate", {"format": "md", "content": "# Hello\n", "service": "qwen3", "to": "zh"}),
        ("qr", {"image_base64": image}),
        ("card", {"text": "Test", "result": "测试"}))
    assert detected["structuredContent"]["code"] == "en"
    assert "苹果" in word["structuredContent"]["text"]
    assert [v["service"] for v in variants["structuredContent"]["results"]] == ["ecdict", "qwen3"]
    assert edited["structuredContent"]["action"] == "proofread"
    assert note["structuredContent"]["phrase"] == "heads-up"
    assert rewrite["structuredContent"]["text"] == "Please send the report."
    assert "details" in reply["structuredContent"]["text"]
    assert reply["structuredContent"]["service"] == "preset"
    assert "# 早上好。" in doc["structuredContent"]["content"]
    assert qr["isError"]  # The bilingual card contains no QR code.
    block = picture["content"][0]
    assert block["type"] == "image" and base64.b64decode(block["data"]).startswith(PNG)
    assert not fixture.anki
    args = {"text": "apple", "result": "苹果"}
    refused, local, saved = rpc(True, ("collect", args),
                                ("collect", {**args, "save": True, "local_only": True}),
                                ("collect", {**args, "save": True}), collection=True)
    assert refused["isError"] and local["isError"]
    assert saved["structuredContent"]["saved"]
    assert [r["action"] for r in fixture.anki] == ["createDeck", "addNote"]
    assert fixture.anki[1]["params"]["note"]["fields"]["Front"] == "apple"
    print("MCP tools, structured results, native media and restricted wordbook writes passed")


def check_native_card(text, expected):
    assert text.strip(), "Empty system OCR response"
    if expected not in text:
        print("::warning::System OCR missed text on a generated share card.")


def check_cli(home, env, port):
    reader = APP.with_name("RiboReading")
    if reader.exists():
        probe = subprocess.run([reader, "--available"], env=env, timeout=20)
        # The helper also needs to start on Macs without a downloaded model.
        assert probe.returncode in (0, 2), probe.returncode
        print("On-device reader launch passed")

    def run(*args, status=0, stdin=None):
        # A newly signed binary may trigger the same Vision compilation as prepare-ocr.py.
        timeout = 240 if args[0] == "ocr" else 30
        result = subprocess.run([APP, "--json", *args], env=env, capture_output=True,
                                text=True, timeout=timeout, input=stdin)
        assert result.returncode == status, (args, result)
        return json.loads(result.stdout)

    guide = run("skill")
    markdown = subprocess.check_output([APP, "skill"], env=env, timeout=10, text=True)
    assert guide == {
        "name": "ribotran", "markdown": markdown,
        "configured_http": {"base_url": f"http://127.0.0.1:{port}", "auth_required": False},
    }
    assert markdown.startswith("---\nname: ribotran\n")
    assert json.loads(markdown.split("```json\n", 1)[1].splitlines()[0]) == str(APP.resolve())
    assert "lookup --local-only --service ecdict apple" in markdown
    assert "Omit `--service`" in markdown and "requires_remote" in markdown
    assert "苹果" in run("lookup", "--local-only", "apple")["text"]
    for client in (".agents", ".claude"):
        assert not (home / client / "skills/ribotran/SKILL.md").exists()
    isolated = home / "skill-check"
    config = isolated / "RiboTran/config.json"
    config.parent.mkdir(parents=True)
    for enabled in (True, False):
        config.write_text(json.dumps({"server_enabled": enabled, "server_auth_required": True,
                                      "server_port": 49517, "model": {"endpoint": "local-private"}}))
        info = json.loads(subprocess.check_output(
            [APP, "--json", "skill"], env=dict(env, RIBOTRAN_CONFIG_DIR=str(isolated)),
            text=True, timeout=10))
        expected = {"base_url": "http://127.0.0.1:49517", "auth_required": True} if enabled else None
        assert info == {**guide, "configured_http": expected}
    print("Agent skill, executable path, HTTP settings and offline lookup passed")

    assert run("config", status=64)["error"] == "configuration-moved"
    assert run("ocr", home / "missing.png", status=69)["error"]
    image = home / "card.png"
    for status, source, output, extra in [
        (64, "Hello", image, ["--incomplete", "invalid"]),
        (69, "Hello\n" * 325, image, []),
        (74, "Hello", home, []),
    ]:
        error = run("card", "--source", source, "--result", "你好", "--out", output,
                    *extra, status=status)
        assert error["error"] and error["path"] == str(output), error
        assert not image.exists()
    card = run("card", "--source", "Hello world", "--result", "你好世界", "--out", image)
    assert card["png_bytes"] == image.stat().st_size
    original = image.read_bytes()
    blocked = run("card", "--source", "Other", "--result", "其他", "--out", image, status=74)
    assert "已存在" in blocked["error"] and image.read_bytes() == original
    text = run("ocr", image)["text"]
    assert "hello" in text.lower() and "你好" in text, text
    bilingual = home / "bilingual.png"
    run("card", "--source", "A day at the library", "--result", "图书馆的一天", "--out", bilingual)
    lines = run("ocr", bilingual)["text"].splitlines()
    assert [line.replace(" ", "") for line in lines] == ["Adayatthelibrary", "图书馆的一天"], lines
    report = run("check", "--verbose")
    assert report["ok"] and report["reply"] == "你好"
    services = run("services", "--local-only")
    assert all(s["local"] for key in ("translate", "ocr", "tts") for s in services[key])
    assert "苹果" in run("translate", "--service", "ecdict", "--local-only", stdin="apple")["text"]
    assert run("detect", stdin="A sunny day in the park.")["code"] == "en"
    assert run("batch", "--to", "zh", "--service", "qwen3", "--local-only",
               stdin='["Morning", "", "Morning"]') == ["早上好。", "", "早上好。"]
    compared = run("compare", "apple", "--services", "ecdict,qwen3", "--to", "zh", "--local-only")
    assert "苹果" in compared["results"][0]["text"] and compared["results"][1]["text"] == "早上好。"
    assert run("action", "please send the report", "--action", "proofread",
               "--local-only")["text"] == "Please send the report."
    assert run("explain", "Give me a heads-up.", "--selection", "heads-up",
               "--local-only")["phrase"] == "heads-up"
    assert run("rewrite", "Please send the report.", "--style", "formal", "--local-only")["service"] == "qwen3"
    assert "details" in run("reply", "details", "--to", "en", "--local-only")["text"]
    assert run("qr", image, status=69)["error"]
    source, dest = home / "source.srt", home / "result.srt"
    cue = "1\n00:00:01,000 --> 00:00:02,000\n"
    source.write_text(cue + "Good morning.\n")
    command = ("document", source, "--out", dest, "--to", "zh", "--service", "qwen3", "--local-only")
    assert run(*command)["segments"] == 1
    assert dest.read_text() == cue + "早上好。\n"
    assert run(*command, status=74)["error"] and source.read_text() == cue + "Good morning.\n"
    for args in [("collect", "word", "--result", "单词"), ("mcp", "--allow-collection")]:
        blocked = subprocess.run([APP, *args], input="", env=env, capture_output=True, text=True, timeout=15)
        assert blocked.returncode != 0
    assert run("translate", "script", "--to", "zh")["text"] == "译文 script"
    assert run("translate", "private", "--local-only", status=69)["error"]
    assert run("ocr", image, "--to", "zh", "--translate-service", "google")["text"].startswith("译文 ")
    assert APP.with_name("RiboSpeech").is_file()
    speech = home / "朗读.wav"
    result = run("tts", "--lang", "en", "--local-only", "--out", speech, stdin="Good evening.")
    assert result["bytes"] == speech.stat().st_size and result["mime_type"] == "audio/wav"
    check_audio(speech.read_bytes())
    assert run("tts", "Hello", "--service", "missing", "--out", speech, status=74)["error"]
    assert result["bytes"] == speech.stat().st_size
    print("CLI, share card and bundled OCR passed")
    return image


def check_open_service(base, services, endpoint):
    """Run every advertised read-only example through the console's real origin policy."""
    origin = base.rstrip("/")
    for path, mime in [("console", "text/html"), ("console/", "text/html"),
                       ("console/style.css", "text/css"), ("console/app.js", "text/javascript"),
                       ("console/client.js", "text/javascript"), ("console/brand.svg", "image/svg+xml")]:
        with urlopen(base + path, timeout=5) as response:
            assert response.headers.get_content_type() == mime
            assert response.headers["Cache-Control"] == "no-store"
            assert "frame-ancestors 'none'" in response.headers["Content-Security-Policy"]
            assert response.read()
    headers = {"Sec-Fetch-Site": "same-origin", "X-RiboTran-Console": "1"}
    with urlopen(base + "skill.md", timeout=5) as response:
        assert response.headers.get_content_type() == "text/markdown"
        assert response.headers["Cache-Control"] == "no-store"
        guide = response.read().decode()
        assert guide.startswith("---\nname: ribotran\n") and base + "openapi.json" in guide
        assert len(guide.encode()) < 4096
        assert all(private not in guide for private in (endpoint, str(APP), "/collect", "RIBOTRAN_TOKEN"))
        for item in services["endpoints"]:
            assert f" /v1{item['path']}`" in guide
            for name in item["inputSchema"].get("required", []):
                assert name in next(line for line in guide.splitlines() if f" /v1{item['path']}`" in line)
    with urlopen(Request(base + "openapi.json", headers=headers), timeout=5) as response:
        spec = json.load(response)
        assert spec["openapi"] == "3.1.1"
        assert spec["servers"] == [{"url": base + "v1"}]
        assert set(spec["paths"]) == {item["path"] for item in services["endpoints"]}
        assert endpoint not in str(spec) and "/collect" not in spec["paths"]
    headers.update({"Origin": origin, "Content-Type": "application/json"})
    for item in services["endpoints"]:
        path = item["path"]
        example = item["example"]
        assert example["local_only"] and "POST" in item["methods"]
        operation = spec["paths"][path]["post"]
        assert operation["operationId"] == item["name"]
        request = operation["requestBody"]["content"]["application/json"]
        assert request == {"schema": item["inputSchema"], "example": example}
        with urlopen(Request(base + "v1" + path, json.dumps(example).encode(), headers), timeout=30) as response:
            mime = response.headers.get_content_type()
            assert mime in operation["responses"]["200"]["content"], path
            assert response.headers.get("Cache-Control") == "no-store"
            if path == "/card":
                assert response.read().startswith(PNG)
            elif path == "/tts":
                check_audio(response.read())
            else:
                reply = json.load(response)
                assert reply["code"] == 200 and reply["data"], path
                if path == "/qr":
                    assert reply["data"] == "RiboTran"
                if path == "/compare":
                    assert all("text" in result for result in reply["data"]["results"]), reply
    print("Console assets, OpenAPI and all 16 read-only examples passed")


def check_saved_defaults(save, env, post, fixture):
    """Two already-connected clients and HTTP should see the next saved selection."""
    from contextlib import ExitStack
    from select import select

    request_id = 0

    def request(proc, method, params):
        nonlocal request_id
        request_id += 1
        msg = dict(jsonrpc="2.0", id=request_id, method=method, params=params)
        proc.stdin.write(json.dumps(msg) + "\n")
        proc.stdin.flush()
        assert select([proc.stdout], [], [], 30)[0], f"{method} timed out"
        reply = json.loads(proc.stdout.readline())
        assert reply["id"] == request_id and "result" in reply, reply
        return reply["result"]

    def call(proc, tool, **args):
        return request(proc, "tools/call", {"name": "ribotran_" + tool, "arguments": args})

    def cli(*args, status=0):
        result = subprocess.run([APP, "--json", *args], env=env, capture_output=True, timeout=30)
        assert result.returncode == status, (args, result)
        return json.loads(result.stdout)

    def check_discovery(allowed):
        tools = {t["name"]: t for t in request(remote, "tools/list", {})["tools"]}
        assert ("ribotran_collect" in tools) is allowed
        assert tools["ribotran_translate"]["annotations"]["openWorldHint"] is allowed
        assert call(remote, "services")["structuredContent"]["can_collect"] is allowed
        assert not call(local, "services")["structuredContent"]["can_collect"]

    with ExitStack() as stack:
        agents = []
        for flags in ([], ["--allow-remote", "--allow-collection"]):
            proc = stack.enter_context(subprocess.Popen([APP, "mcp", *flags], env=env,
                                       stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True))
            agents.append(proc)
            request(proc, "initialize", {"protocolVersion": "2025-11-25", "capabilities": {},
                                         "clientInfo": {"name": "defaults-test", "version": "1"}})
            proc.stdin.write('{"jsonrpc":"2.0","method":"notifications/initialized"}\n')
            proc.stdin.flush()
        local, remote = agents
        stack.callback(save)
        assert "translate" in call(local, "services")["structuredContent"]["requires_remote"]
        assert call(local, "translate", text="private")["isError"]
        assert call(remote, "translate", text="connected", to="zh")["structuredContent"]["text"] == "译文 connected"
        values = dict(translate_service="qwen3", writing_service="qwen3-small",
                      recognize_service="qrcode", dictionary_service="bing_dict")
        save(**values)
        image = Path(__file__).resolve().parents[1] / "crates/app/src/api/qr.png"
        encoded = base64.b64encode(image.read_bytes()).decode()
        catalog = post("services", {"local_only": True})["data"]
        assert catalog["lookup_default"] is None and catalog["requires_remote"] == ["lookup"]
        assert "bing_dict" not in str(catalog)
        assert post("services", {})["data"]["lookup_default"] == "bing_dict"
        try:
            post("v1/lookup", {"text": "apple", "local_only": True})
        except HTTPError as error:
            assert error.code == 400 and "仅限本机" in str(json.load(error))
        else:
            raise AssertionError("Local-only calls must reject a saved remote dictionary")
        assert post("translate", {"text": "Good morning.", "to": "zh"})["data"] == "早上好。"
        assert post("page_translate", {"texts": ["Good morning."], "to": "zh"})["data"] == ["早上好。"]
        assert post("ocr_recognize", {"image_base64": encoded, "local_only": True})["data"] == "RiboTran"
        assert cli("ocr", image, "--local-only")["text"] == "RiboTran"
        assert cli("translate", "Good morning.", "--local-only", "--to", "zh")["text"] == "早上好。"
        assert cli("lookup", "apple", "--local-only", "--service", "ecdict")["service"] == "ecdict"
        assert cli("services", "--local-only")["requires_remote"] == ["lookup"]
        assert call(local, "lookup", text="apple")["isError"]
        for proc in agents:
            assert call(proc, "translate", text="Morning", to="zh")["structuredContent"]["text"] == "早上好。"
            assert call(proc, "action", text="send report", action="proofread")["structuredContent"]["service"] == "qwen3-small"
            assert call(proc, "ocr", image_base64=encoded)["structuredContent"]["text"] == "RiboTran"
            doc = call(proc, "document_translate", format="md", content="# Hello\n", to="zh")
            assert doc["structuredContent"]["service"] == "qwen3"
        values["dictionary_service"] = "ecdict"
        save(**values)
        for proc in agents:
            assert "苹果" in call(proc, "lookup", text="apple")["structuredContent"]["text"]
            assert call(proc, "translate", text="Good morning.", to="zh")["structuredContent"]["text"] == "早上好。"
        assert post("lookup", {"text": "apple"})["data"]["service"] == "ecdict"
        assert cli("lookup", "apple", "--local-only")["service"] == "ecdict"

        invitation = "Can you join us on Friday at noon?"
        draft = cli("reply", "accept", "--source", invitation, "--to", "en", "--local-only")
        assert draft["service"] == "preset" and "join" in draft["text"]
        args = dict(text="accept", source=invitation, to="en")
        assert call(local, "reply", **args)["structuredContent"] == post("reply", args)["data"] == draft
        assert cli("reply", "我会先确认。", "--source", invitation, "--service", "model")["service"] == "model"
        assert "我会先确认" in str(fixture.models[-1]) and invitation not in str(fixture.models[-1])

        check_terms(save, cli, post, fixture, local, remote, call)
        check_discovery(True)
        save(local_only=True, http_collection=True)
        assert post("config", {})["data"]["local_only"]
        assert not post("services", {"local_only": False})["data"]["can_collect"]
        check_discovery(False)
        def counters():
            return tuple(map(len, (fixture.seen, fixture.models, fixture.chats, fixture.anki)))

        baseline = counters()
        record = Path(env["HOME"]) / "Library/Application Support/RiboTran/check.json"
        previous = record.read_bytes() if record.exists() else None
        check = cli("check", "--verbose", status=69)
        assert not check["ok"] and "仅限本机" in check["reason"]
        assert (record.read_bytes() if record.exists() else None) == previous
        assert call(remote, "collect", text="private", result="保密", save=True)["isError"]
        assert call(remote, "lookup", text="apple")["structuredContent"]["service"] == "ecdict"
        assert "translate" in cli("services")["requires_remote"]
        for path, body in [
                ("translate", dict(text="private")),
                ("page_translate", dict(texts=["private"])),
                ("document_translate", dict(format="md", content="# private\n", to="zh")),
                ("action", dict(text="private", action="proofread", service="model")),
                ("reply", dict(text="我会先确认。", source=invitation, service="model", to="en")),
                ("ocr_translate", dict(image_base64=encoded, translate_service="google", to="zh")),
        ]:
            tool = "translate_batch" if path == "page_translate" else path
            failure = call(remote, tool, **body, local_only=False)
            assert failure.get("isError") and "仅限本机" in str(failure), (tool, failure)
            try:
                post("v1/" + path, {**body, "local_only": False})
            except HTTPError as error:
                assert error.code == 400 and "仅限本机" in str(json.load(error))
            else:
                raise AssertionError("Saved local-only policy must take priority")
        assert "private" not in fixture.seen
        assert counters() == baseline, (baseline, counters())
        save()
        check_discovery(True)
        assert call(remote, "translate", text="restored", to="zh")["structuredContent"]["text"] == "译文 restored"
        assert call(local, "translate", text="private")["isError"]
    print("Saved defaults updated live across two MCP sessions, HTTP and CLI")


def check_terms(save, cli, post, fixture, local, remote, call):
    word, name = "CloudLark", "测试云雀"
    terms = [dict(source=word, translation=name, to="zh"),
             dict(source="色彩中枢", translation="color hub", to="en")]
    save(glossary=terms, english_spelling="british")
    for view in (post("config", {}), post("services", {}), cli("services"), call(remote, "services")):
        assert all(t[field] not in str(view) for t in terms for field in ("source", "translation"))

    sent = len(fixture.seen)
    calls = len(fixture.chats), len(fixture.models)
    assert cli("translate", word, "--to", "zh", "--local-only")["text"] == name
    assert cli("translate", word, "--from", "auto", "--to", "zh", "--local-only")["text"] == name
    assert cli("translate", "色彩中枢", "--to", "en")["text"] == "color hub"
    assert call(local, "lookup", text=word, to="zh")["structuredContent"]["service"] == "glossary"
    assert call(remote, "translate", text=word, to="zh")["structuredContent"]["text"] == name
    assert post("translate", {"text": word, "to": "zh"})["data"] == name
    assert post("page_translate", {"texts": [word, ""], "to": "zh"})["data"] == [name, ""]
    doc = dict(format="md", content=f"# {word}\n", to="zh")
    assert post("document_translate", doc)["data"]["content"] == f"# {name}\n"
    assert post("document_translate", dict(doc, local_only=True))["data"]["content"] == f"# {name}\n"
    assert post("page_translate", dict(texts=[word, "", word], to="zh", local_only=True))["data"] == [name, "", name]
    assert len(fixture.seen) == sent

    # Only the masked sentence reaches the engine, even in a partly local batch.
    mixed, answer = f"Review {word} before Friday.", f"请在周五前检查{name}。"
    masked = "Review RTTERM0X before Friday."
    fixture.answers[masked] = "请在周五前检查RTTERM0X。"
    assert cli("translate", mixed, "--to", "zh")["text"] == answer
    assert call(remote, "translate", text=mixed, to="zh")["structuredContent"]["text"] == answer
    assert post("translate", {"text": mixed, "to": "zh"})["data"] == answer
    assert post("page_translate", {"texts": [word, mixed, word], "to": "zh"})["data"] == [name, answer, name]
    doc["content"] += f"\n{mixed}\n"
    assert post("document_translate", doc)["data"]["content"] == f"# {name}\n\n{answer}\n"
    assert fixture.seen[sent:] == [masked] * 5, fixture.seen[sent:]

    source = "分析色彩中枢的颜色和行为。"
    english = "分析RTTERM0X的颜色和行为。"
    fixture.answers[english] = "We analyze the color and behavior of RTTERM0X."
    expected = "We analyse the colour and behaviour of color hub."
    assert cli("translate", source, "--to", "en")["text"] == expected
    assert post("page_translate", {"texts": [source], "to": "en"})["data"] == [expected]
    document = post("document_translate", dict(format="txt", content=source, to="en"))
    assert document["data"]["content"] == expected + "\n", document

    missing = f"Remove {word} from the list."
    dropped = "Remove RTTERM0X from the list."
    fixture.answers[dropped] = "damaged-output"
    cli_error = cli("translate", missing, "--to", "zh", status=69)
    assert "术语" in cli_error["error"] and "text" not in cli_error
    mcp_error = call(remote, "translate", text=missing, to="zh")
    assert mcp_error["isError"] and "structuredContent" not in mcp_error
    errors = [cli_error, mcp_error]
    for route, body in [("translate", dict(text=missing)), ("page_translate", dict(texts=[word, missing])),
                        ("document_translate", dict(format="md", content=f"# {word}\n\n{missing}"))]:
        try:
            post("v1/" + route, {**body, "to": "zh"})
        except HTTPError as error:
            payload = json.load(error)
            assert error.code == 400 and "data" not in payload
            errors.append(payload)
        else:
            raise AssertionError((route, "accepted an incomplete translation"))
    for message in map(str, errors):
        assert "术语" in message and "damaged-output" not in message and "RTTERM" not in message
    assert fixture.seen[sent:] == [masked] * 5 + [english] * 3 + [dropped] * 5, fixture.seen[sent:]
    assert calls == (len(fixture.chats), len(fixture.models))
    print("Personal terminology, masked requests, spelling and damaged translations passed")


def check_lookup_load(proc, post, fixture, count):
    """Exercise the running desktop process, not CLI launches or remote models."""
    queries = [("apple", "苹果"), ("code review", "代码审查"),
               ("pull request", "拉取请求"), ("feature flag", "功能开关")]

    def resident_mib():
        return int(subprocess.check_output(
            ["/bin/ps", "-o", "rss=", "-p", str(proc.pid)], text=True
        ).strip()) / 1024

    def lookup(index):
        word, expected = queries[index % len(queries)]
        start = time.perf_counter()
        data = post("v1/lookup", dict(text=word, to="zh", local_only=True, service="ecdict"))["data"]
        elapsed = 1000 * (time.perf_counter() - start)
        assert data["service"] == "ecdict" and expected in data["text"], data
        return elapsed

    sent = (len(fixture.seen), len(fixture.models), len(fixture.chats))
    for i in range(12):
        lookup(i)
    memory = [resident_mib()]
    times = []
    for i in range(count):
        times.append(lookup(i))
        if (i + 1) % 50 == 0 or i + 1 == count:
            memory.append(resident_mib())
    assert sent == (len(fixture.seen), len(fixture.models), len(fixture.chats))
    print(f"Local lookup n={count} median {statistics.median(times):.2f} ms, "
          f"p95 {sorted(times)[(95 * count - 1) // 100]:.2f} ms, "
          f"desktop RSS (MiB) warm {memory[0]:.1f}, sampled max {max(memory):.1f}, "
          f"end {memory[-1]:.1f}. No translator or model calls.")


def exercise(home, fixture, background=False):
    config = home / "Library/Application Support/RiboTran/config.json"
    config.parent.mkdir(parents=True)
    with socket.socket() as sock:
        sock.bind(("127.0.0.1", 0))
        port = sock.getsockname()[1]
    endpoint = f"http://127.0.0.1:{fixture.server_port}"
    settings = {
        "server_enabled": True,
        "server_port": port,
        "check_updates": False,
        "my_language": "简体中文",
        "foreign_language": "English",
        "server_allowed_origins": ["http://localhost:3000"],
        "model": {"model": "test-model", "auth": "none", "endpoint": endpoint + "/v1/chat/completions"},
        "translate_service": "google",
        "recognize_service": "rapid",
        "writing_service": "qwen3",
        "collection_service": "anki",
        "services": [
            {"kind": "translate", "id": "google", "options": {"custom_url": endpoint}},
            {"kind": "translate", "id": "qwen3", "options": {"port": str(fixture.server_port)}},
            {"kind": "translate", "id": "qwen3-small", "options": {"port": str(fixture.server_port)}},
            {"kind": "collection", "id": "anki", "options": {"endpoint": endpoint + "/anki"}},
        ],
        "selection_bar": False,
        "shortcut": None,
        "layer_shortcut": None,
        "capture_shortcut": None,
        "improvement_shortcut": None,
    }
    config.write_text(json.dumps(settings))

    def save(**values):
        staged = config.with_suffix(".next")
        staged.write_text(json.dumps({**settings, **values}))
        staged.replace(config)
        # The desktop watcher revokes in-flight requests when it reloads the policy.
        # Let it process the atomic save before starting a new request.
        time.sleep(0.2)

    doc = home / "example.md"
    original = "\ufeff````md\n```\nkeep this code\n````\n\n# Example\n\nMeeting notes\n"
    doc.write_text(original)
    env = {k: v for k, v in os.environ.items() if not k.startswith("RIBOTRAN_")}
    # Rust reads HOME for the config. Vision needs the system's own Core Foundation home.
    env.pop("CFFIXED_USER_HOME", None)
    env.update(HOME=str(home))
    image = check_cli(home, env, port)
    comparison = home / "ocr-results"
    reports = comparison / "default"
    subprocess.run(
        ["node", Path(__file__).with_name("ocr-benchmark.cjs"), "--app", APP, "--compare", "--output", comparison,
         *(["--diagnostics"] if os.environ.get("GITHUB_ACTIONS") == "true" else [])],
        check=True,
    )
    expected = sorted(file.stem for file in SAMPLES.glob("*.json"))
    for service in ("default", "system"):
        summary = json.loads((comparison / service / "summary.json").read_text(encoding="utf-8"))
        statuses = [r["status"] for r in summary["results"]]
        allowed = {"PASS", "FAIL"} if service == "system" else {"PASS"}
        if (type(summary["measured"]) is not int or type(summary["failed"]) is not int
                or summary["platform"] != "darwin" or summary["failed"] != statuses.count("FAIL") or summary["measured"] != 0
                or summary["service"] != service or len(expected) < 19
                or [r["id"] for r in summary["results"]] != expected
                or not set(statuses) <= allowed):
            raise RuntimeError(f"Incomplete macOS {service} OCR acceptance results")
    encoded = base64.b64encode(image.read_bytes()).decode()
    cli_invoice = (reports / "invoice-table.actual.txt").read_text()
    check_mcp(env, encoded, fixture, cli_invoice)
    if not background:
        env.update(RIBOTRAN_OPEN_DOCUMENT=str(doc), RIBOTRAN_CAPTURE_TEST="1",
                   RIBOTRAN_CAPTURE_FILE=str(SAMPLES / "journal-columns.png"))
    base = f"http://127.0.0.1:{port}/"

    def post(route, body, origin=None):
        headers = {"Content-Type": "application/json"}
        if origin:
            headers["Origin"] = origin
        request = Request(base + route, json.dumps(body).encode(), headers)
        with urlopen(request, timeout=10) as response:
            return json.load(response)

    start = time.monotonic()
    proc = subprocess.Popen([APP], env=env)
    try:
        # Catch a policy swap on launch by probing as soon as the socket
        # opens. This profile has no credential reads to wait for.
        while time.monotonic() - start < 15:
            if proc.poll() is not None:
                raise RuntimeError("Desktop process exited during launch")
            try:
                with urlopen(base, timeout=1) as response:
                    assert json.load(response)["data"] == "RiboTran"
                    break
            except HTTPError:
                raise
            except OSError:
                time.sleep(0.01)
        else:
            raise TimeoutError("Local service did not start")
        print(f"Local service ready in {time.monotonic() - start:.3f} s")
        with urlopen(base + "config", timeout=5) as response:
            exposed = json.load(response)["data"]
            assert exposed["server_port"] == port
            assert exposed["dictionary_service"] == "ecdict"
            assert "model" not in exposed and "services" not in exposed and endpoint not in str(exposed)
        with urlopen(base + "services?local_only=true", timeout=5) as response:
            services = json.load(response)["data"]
            assert services["local_only"] and {s["name"] for s in services["endpoints"]} == TOOLS
            assert {s["id"] for s in services["tts"]} >= {"system", "phonon", "kokoro"}
        assert post("services", {"local_only": True})["data"] == services
        check_open_service(base, services, endpoint)
        assert post("lookup", {"text": "apple"})["data"]["service"] == "ecdict"
        assert post("detect", {"text": "Hello, welcome to the test."})["data"]["code"] == "en"
        assert post("action", {"text": "send report", "action": "proofread"})["data"]["service"] == "qwen3"
        assert post("reply", {"text": "details", "to": "en"})["data"]["text"].endswith("details?")
        card = json.dumps({"text": "Good morning.", "result": "早上好。"}).encode()
        with urlopen(Request(base + "card", card, {"Content-Type": "application/json"}), timeout=10) as response:
            assert response.headers.get_content_type() == "image/png"
            png = response.read()
            assert png.startswith(PNG)
        card_request = {"local_only": True, "image_base64": base64.b64encode(png).decode()}
        assert "早上好" in post("ocr_recognize", card_request)["data"]
        check_native_card(post("ocr_recognize", {**card_request, "service": "system"})["data"], "早上好")
        assert post("translate", {"text": "private", "local_only": True})["code"] == 400
        assert "private" not in fixture.seen
        assert post("translate", {"text": "request", "service": "google"})["data"] == "译文 request"
        request = {"image_base64": "data:image/png;base64," + encoded}
        assert "你好" in post("ocr_recognize", {**request, "local_only": True})["data"]
        check_native_card(post("ocr_recognize", {**request, "service": "system", "local_only": True})["data"], "你好")
        assert post("ocr_translate", {**request, "to": "zh"})["data"].startswith("译文 ")
        assert post("ocr_translate", {**request, "local_only": True})["code"] == 400
        page = {"image_base64": base64.b64encode((SAMPLES / "invoice-table.png").read_bytes()).decode(),
                "translate_service": "google", "to": "zh"}
        translated = post("ocr_translate", page)["data"]
        assert translated.startswith("译文 ")
        check_invoice(translated[len("译文 "):], cli_invoice)
        assert translated[len("译文 "):] in fixture.seen
        assert post("ocr_recognize", {"image_base64": "bad!"})["code"] == 400
        assert post("ocr_recognize", {"path": str(image)})["code"] == 400
        body = json.dumps({"text": "Hello world.", "lang": "en", "local_only": True}).encode()
        with urlopen(Request(base + "tts", body, {"Content-Type": "application/json"}), timeout=20) as response:
            assert response.headers.get_content_type() == "audio/wav"
            check_audio(response.read())
        for route, body, origin, expected in [
            ("v1/translate", {"text": " "}, None, 400),
            ("v1/page_translate", {"texts": [42]}, None, 400),
            ("v1/ocr_recognize", {}, None, 400),
            ("v1/ocr_translate", {"to": "zh"}, None, 400),
            ("lookup", {"text": "word", "path": "/test"}, None, 400),
            ("compare", {"text": "private", "services": ["google", "bogus"]}, None, 400),
            ("document_translate", {"format": "md", "path": "/test"}, None, 400),
            ("card", {"text": "source only"}, None, 400),
            ("action", {"text": "private", "service": "model", "local_only": True}, None, 400),
            ("action", {"text": "private"}, "chrome-extension://test", 403),
            ("collect", {"text": "word", "result": "单词", "save": True}, None, 403),
            ("tts", {"text": ""}, None, 400),
            ("tts", {"text": "test"}, "https://example.org", 403),
            ("page_translate", {"texts": ["test"], "service": "google"}, "chrome-extension://test", 403),
        ]:
            try:
                post(route, body, origin)
            except HTTPError as error:
                assert error.code == expected and json.load(error)["code"] == expected
            else:
                raise AssertionError((route, "request unexpectedly accepted"))
        assert "private" not in fixture.seen and len(fixture.anki) == 2
        save(http_collection=True)
        try:
            assert post("services", {})["data"]["can_collect"]
            with urlopen(base + "openapi.json", timeout=5) as response:
                collect = json.load(response)["paths"]["/collect"]["post"]
                assert collect["requestBody"]["content"]["application/json"]["example"]["save"] is True
            assert not post("services", {"local_only": True})["data"]["can_collect"]
            assert post("collect", {"text": "word", "result": "单词", "save": True})["data"]["saved"]
            assert len(fixture.anki) == 4
        finally:
            save()
        print("HTTP discovery, redaction, PNG to OCR, local policy, explicit writes and WAV passed")
        cors_request = Request(base + "services", method="OPTIONS", headers={"Origin": "http://localhost:3000"})
        with urlopen(cors_request, timeout=5) as response:
            assert response.status == 204
            assert response.headers.get("Access-Control-Allow-Origin") == "http://localhost:3000"
        query = urlencode({"text": "C++ & tea?", "from": "en", "to": "zh"})
        with urlopen(base + "translate?" + query, timeout=5) as response:
            assert json.load(response)["data"] == "译文 C++ & tea?"
        for route in ("ocr_recognize", "ocr_translate"):
            assert post(route, {"screenshot": False})["code"] == 400
            assert post(route, {"screenshot": "false"})["code"] == 400
            assert post(route, {"screenshot": True, "path": "unexpected"})["code"] == 400
        for route in ("translate", "input_translate"):
            assert post(route, {"text": "  "})["code"] == 400
        try:
            post("config", {}, "https://example.org")
        except HTTPError as error:
            assert error.code == 403
        else:
            raise AssertionError("Unexpected browser access to settings")
        texts = ["Good morning", "The meeting starts tomorrow.", "Good morning",
                 "已经是简体中文。", "Good morning"]
        answer = post("page_translate", {"texts": texts, "to": "简体中文"}, "chrome-extension://test")
        assert answer["data"] == [text if i == 3 else "译文 " + text
                                  for i, text in enumerate(texts)], answer
        assert fixture.seen.count("Good morning") == 1
        assert texts[3] not in fixture.seen
        assert post("page_translate", {"texts": ["", "  "]})["data"] == ["", "  "]
        assert post("page_translate", {"texts": [42]})["code"] == 400
        samples = []
        for _ in range(20):
            start = time.monotonic()
            result = post("translate", {"text": "Hello", "to": "简体中文"})
            assert result["data"] == "译文 Hello", result
            samples.append(1000 * (time.monotonic() - start))
        print(f"Loopback n=20 median {statistics.median(samples):.1f} ms, p95 {sorted(samples)[18]:.1f} ms")

        def wait_for_text(fragment):
            for _ in range(150):
                if any(fragment in text for text in fixture.seen):
                    return
                time.sleep(0.1)
            raise AssertionError((fragment, fixture.seen))

        if not background:
            wait_for_text("Meeting notes")
            wait_for_text("City Transport Review")
            page = next(text for text in fixture.seen if "City Transport Review" in text)
            assert page == (reports / "journal-columns.actual.txt").read_text().strip(), len(page)
            assert page.index("184 journeys") < page.index("What the trial") < page.index("Page 18")
            assert post("input_translate", {"text": "Panel sample"})["data"] == "ok"
            wait_for_text("Panel sample")
        assert not any("keep this code" in text for text in fixture.seen)
        assert doc.read_text() == original
        assert proc.poll() is None
        count = int(os.environ.get("RIBOTRAN_LOOKUP_REQUESTS", "0"))
        if count > 0:
            check_lookup_load(proc, post, fixture, count)
        check_saved_defaults(save, env, post, fixture)
        print("Background checks passed (window tests skipped)" if background else "Desktop smoke tests passed")
    finally:
        if proc.poll() is None:
            proc.terminate()
            try:
                proc.wait(timeout=5)
            except subprocess.TimeoutExpired:
                proc.kill()
                proc.wait()


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("--background", action="store_true",
                        help="skip opening the document, capture and translation windows on a busy desktop")
    args = parser.parse_args()
    with tempfile.TemporaryDirectory() as directory, ThreadingHTTPServer(("127.0.0.1", 0), Translator) as server:
        server.seen = []
        server.answers = {}
        server.models = []
        server.anki = []
        server.chats = []
        threading.Thread(target=server.serve_forever, daemon=True).start()
        try:
            exercise(Path(directory), server, args.background)
        finally:
            server.shutdown()
