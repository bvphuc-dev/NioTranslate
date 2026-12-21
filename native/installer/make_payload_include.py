#!/usr/bin/env python3
"""Prepare NSIS include text for exactly one reviewed local payload, not a release."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import stat

LANGUAGES = ("chi_sim", "eng", "fra", "jpn", "kor", "rus", "spa")
PINS = Path(__file__).resolve().parents[1] / "build-pins" / "TESSDATA-FAST-7.tsv"
FILES = {
    "NioTranslate.exe": "app",
    "NOTICE.txt": "notice",
    "ocr/licenses/leptonica.txt": "notice",
    "ocr/licenses/tesseract-AUTHORS": "notice",
    "ocr/licenses/tesseract.txt": "notice",
    "ocr/tesseract.exe": "ocr-exe",
    **{f"ocr/tessdata/{lang}.traineddata": "ocr-model" for lang in LANGUAGES},
    **{f"ocr/licenses/{lang}.traineddata.txt": "notice" for lang in LANGUAGES},
}


def read_pins(path):
    lines = path.read_text(encoding="ascii").splitlines()
    if not lines or lines[0].split("\t") != [
        "language", "upstream_revision", "model_bytes", "model_sha256", "license_sha256"
    ]:
        raise ValueError("invalid OCR pin table header")
    expected, seen = {}, set()
    for line in lines[1:]:
        fields = line.split("\t")
        if len(fields) != 5:
            raise ValueError("invalid OCR pin row")
        lang, revision, size, model, license_digest = fields
        if (lang not in LANGUAGES or lang in seen
                or not re.fullmatch(r"[0-9a-f]{40}", revision)
                or not re.fullmatch(r"[1-9][0-9]{0,9}", size)
                or not re.fullmatch(r"[0-9a-f]{64}", model)
                or not re.fullmatch(r"[0-9a-f]{64}", license_digest)):
            raise ValueError("invalid or duplicated OCR language pin")
        seen.add(lang)
        expected[f"ocr/tessdata/{lang}.traineddata"] = (int(size), model)
        expected[f"ocr/licenses/{lang}.traineddata.txt"] = (None, license_digest)
    if seen != set(LANGUAGES):
        raise ValueError("missing required OCR language pin")
    return expected


DIRS = ("ocr", "ocr/licenses", "ocr/tessdata")


def ordinary(path, directory):
    info = path.lstat()
    kind = stat.S_ISDIR if directory else stat.S_ISREG
    return kind(info.st_mode) and not (getattr(info, "st_file_attributes", 0) & 0x400)


def quote(value):
    if any(ord(c) < 32 or ord(c) == 127 or c in "'\u0022$" for c in value):
        raise ValueError("an NSIS path contains an unsafe character")
    return "'" + value + "'"


def fingerprint(root):
    allowed = set(DIRS) | set(FILES)
    expected = read_pins(PINS)
    contents = {}
    for entry in root.iterdir():
        if entry.name not in allowed or not ordinary(entry, entry.name in DIRS):
            raise ValueError("unexpected root payload entry")
    for directory in DIRS:
        folder = root / directory
        if not ordinary(folder, True):
            raise ValueError("a payload directory is missing or redirects")
        for entry in folder.iterdir():
            name = entry.relative_to(root).as_posix()
            if name not in allowed or not ordinary(entry, name in DIRS):
                raise ValueError("unexpected nested payload entry")
    for name, kind in FILES.items():
        path = root / name
        if not ordinary(path, False):
            raise ValueError("an expected payload file is not a regular file")
        with path.open("rb") as f:
            before = os.fstat(f.fileno())
            if not stat.S_ISREG(before.st_mode) or before.st_size < 1:
                raise ValueError("an expected payload file is empty or invalid")
            digest = hashlib.file_digest(f, "sha256").hexdigest()
            after = os.fstat(f.fileno())
        if (before.st_size, before.st_mtime_ns) != (after.st_size, after.st_mtime_ns):
            raise ValueError("an expected payload file changed while hashing")
        if name in expected:
            size, reviewed_digest = expected[name]
            if (size is not None and before.st_size != size) or digest != reviewed_digest:
                raise ValueError(f"packaged OCR file does not match its pinned bytes: {name}")
        contents[name] = {"kind": kind, "bytes": before.st_size, "sha256": digest}
    identity = {
        "schema": "niotranslate-install-payload-fingerprint/1",
        "ocr_runtime_layout": "single-exe-bmp",
        "files": contents,
    }
    canonical = (json.dumps(identity, sort_keys=True, indent=2, ensure_ascii=True) + "\n").encode()
    return hashlib.sha256(canonical).hexdigest()


def include(root, digest):
    win = lambda name: name.replace("/", "\\")
    names = sorted(FILES)
    lines = [
        "; Generated from local payload bytes. This is not a release approval.",
        f'!define NIO_MANIFEST_SHA256 "{digest}"',
    ]

    def macro(name, body):
        lines.extend((f"!macro {name}", *body, "!macroend", ""))

    macro("NioReviewedMakeDirs", (f'  !insertmacro NioCreateSubdir "{win(d)}"' for d in DIRS))
    install = []
    for name in names:
        parent, _, leaf = name.rpartition("/")
        folder = "\\" + win(parent) if parent else ""
        install.append(f"  !insertmacro NioPutFile {quote(folder)} {quote(leaf)} {quote((root / name).as_posix())}")
    macro("NioReviewedInstallFiles", install)
    macro("NioReviewedCheckUninstallTree", (
        line for directory in DIRS for line in (
            f'  StrCpy $0 "$INSTDIR\\{win(directory)}"',
            "  Call un.NioSafeExistingDirectory",
            "  StrCmp $9 1 0 uninstall_unsafe",
        )
    ))
    macro("NioReviewedCheckUninstallFiles", (f'  !insertmacro NioUnCheckRegular "{win(n)}"' for n in names))
    macro("NioReviewedDeleteOtherFiles", (
        f'  !insertmacro NioUnDeleteOne "{win(n)}"' for n in names if n != "NioTranslate.exe"
    ))
    macro("NioReviewedRemoveEmptyDirs", (f'  RMDir "$INSTDIR\\{win(d)}"' for d in reversed(DIRS)))
    return "\n".join(lines)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("payload", type=Path, help="fresh directory containing exactly the twenty reviewed files")
    parser.add_argument("--output", type=Path, help="write new include here; omit to print the fingerprint only")
    parser.add_argument("--expected-fingerprint", help="required when writing an include")
    args = parser.parse_args()
    if bool(args.output) != bool(args.expected_fingerprint):
        parser.error("--output and --expected-fingerprint must be provided together")
    try:
        root = args.payload.absolute()
        if ".." in root.parts or not all(ordinary(p, True) for p in (root, *root.parents)):
            raise ValueError("payload path must contain only ordinary directories")
        digest = fingerprint(root)
        if args.output:
            if not re.fullmatch(r"[0-9a-f]{64}", args.expected_fingerprint) or args.expected_fingerprint != digest:
                raise ValueError("the independently reviewed fingerprint differs")
            output = args.output.absolute()
            if ".." in output.parts or output.is_relative_to(root):
                raise ValueError("write the generated include outside the payload directory")
            if not all(ordinary(p, True) for p in output.parents):
                raise ValueError("the output parent is not an ordinary directory")
            with output.open("x", encoding="utf-8", newline="\n") as f:
                f.write(include(root, digest))
        print(digest)
    except (OSError, ValueError) as e:
        parser.exit(2, f"payload include refused: {e}\n")


if __name__ == "__main__":
    main()
