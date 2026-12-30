"""Prime the signed app's local Vision cache before a macOS installation."""

import json
import os
from pathlib import Path
import subprocess
import sys
import time


root = Path(__file__).resolve().parents[1]
build = root / os.environ.get("RIBOTRAN_BUILD_DIR", "build")
binary = build / "RiboTran.app/Contents/MacOS/ribotran"
sample = root / "crates/macos/src/ocr/prepare.png"
print("Preparing local Vision OCR for the signed app…", flush=True)
start = time.monotonic()
try:
    result = subprocess.run(
        [binary, "--json", "ocr", "--local-only", "--service", "system", sample], capture_output=True, text=True,
        check=True, timeout=240,
    )
    if "".join(json.loads(result.stdout)["text"].split()).lower() != "helloworld你好世界":
        sys.exit("Vision did not recognize the bilingual sample.")
except subprocess.TimeoutExpired:
    sys.exit("Vision initialization exceeded four minutes.")
print(f"Local Vision sample recognized in {time.monotonic() - start:.3f} s")
