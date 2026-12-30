"""Rebuild the bundled English-Chinese dictionary from the pinned CSV."""
import argparse
import csv
import hashlib
import io
import zipfile
from pathlib import Path

# https://github.com/skywind3000/ECDICT/blob/39cfb9672c0906b63569e0453c2e6abfb9ab182a/ecdict.csv
SOURCE_SHA256 = "d1ecbdf9ee2b920afb6f430ca6b6bb9f559588cf0dff86e04bd255f9390843cc"
OUTPUT = Path(__file__).resolve().parents[1] / "crates/core/data/ecdict.zip"


def pack(source):
    data = source.read_bytes()
    if hashlib.sha256(data).hexdigest() != SOURCE_SHA256:
        raise ValueError("Dictionary CSV checksum mismatch. See the source URL in this script.")
    entries = {}
    for row in csv.DictReader(io.StringIO(data.decode("utf-8-sig"), newline="")):
        word = " ".join(row["word"].lower().split())
        text = row["translation"].strip()
        if not word or not text:
            continue
        line = "\t".join((word, row["phonetic"].strip(), text.replace("\t", " ")
                          .replace("\r", "").replace("\n", "\\n")))
        if word not in entries or row["word"] == word:
            entries[word] = line
    # The first word of each independently compressed block is its lower bound.
    # Fix ZIP metadata so the same input and zlib version give the same bytes.
    OUTPUT.parent.mkdir(exist_ok=True)
    words = sorted(entries)
    block_size = 768
    with zipfile.ZipFile(OUTPUT, "w") as dest:
        def write(name, contents):
            info = zipfile.ZipInfo(name)
            info.create_system = 3
            dest.writestr(info, contents, compress_type=zipfile.ZIP_DEFLATED, compresslevel=9)
        write("index", "\n".join(words[::block_size]))
        for start in range(0, len(words), block_size):
            part = words[start:start + block_size]
            write(f"{start // block_size}.tsv", "\n".join(entries[key] for key in part))
    print(f"{len(words):,} entries, {OUTPUT.stat().st_size:,} bytes")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("csv", type=Path)
    pack(parser.parse_args().csv)
