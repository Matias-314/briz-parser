"""Compile pinned native JSON adapters and measure full DOM parsing."""

import argparse
import csv
import hashlib
import json
import os
from pathlib import Path
import platform
import shlex
import subprocess


ROOT = Path(__file__).resolve().parents[1]
BUILD = Path("build/benchmarks")
CXX_FLAGS = ("-std=c++17", "-O3", "-DNDEBUG", "-DSIMDJSON_IMPLEMENTATION_ICELAKE=0")
REFERENCES = {
    "simdjson": ("v3.12.3", "7382dc2be88e53fbc35cb50369b831855656f0fd"),
    "yyjson": ("0.12.0", "8b4a38dc994a110abaec8a400615567bd996105f"),
}


def run(*command, capture=False):
    result = subprocess.run(command, cwd=ROOT, check=True, text=True, capture_output=capture)
    return result.stdout.strip() if capture else None


def download(name, repository):
    tag, commit = REFERENCES[name]
    checkout = BUILD / name
    if not (ROOT / checkout / ".git").is_dir():
        run("git", "-c", "advice.detachedHead=false", "clone", "--quiet",
            "--depth", "1", "--branch", tag, repository, checkout)
    head = run("git", "-C", checkout, "rev-parse", "HEAD", capture=True)
    changes = run("git", "-C", checkout, "status", "--porcelain", capture=True)
    if head != commit or changes:
        raise RuntimeError(f"{checkout} debe contener el commit limpio {commit}")
    return checkout


def build_rust_adapter():
    target = "x86_64-pc-windows-gnu" if os.name == "nt" else next(
        line.removeprefix("host: ") for line in run("rustc", "-vV", capture=True).splitlines()
        if line.startswith("host: ")
    )
    target_dir = BUILD / "rust"
    command = ["cargo", "rustc", "--locked", "--release", "-p", "ulp-json", "--example",
               "json_dom_ffi", "--target-dir", target_dir, "--target", target, "--",
               "--print", "native-static-libs"]
    result = subprocess.run(command, cwd=ROOT, text=True, stderr=subprocess.PIPE)
    if result.returncode:
        raise RuntimeError(result.stderr)
    for line in result.stderr.splitlines():
        if line.startswith("note: native-static-libs: "):
            flags = shlex.split(line.removeprefix("note: native-static-libs: "))
            return target_dir / target / "release/examples/libjson_dom_ffi.a", flags, target
    raise RuntimeError("rustc did not report the native link flags")


def build_benchmark(zig, simdjson, yyjson, rust_library, rust_link_flags):
    simdjson = simdjson / "singleheader"
    yyjson = yyjson / "src"
    yyjson_object = BUILD / "yyjson.o"
    binary = BUILD / ("json_dom.exe" if os.name == "nt" else "json_dom")
    run(zig, "cc", "-O3", "-DNDEBUG", "-c", yyjson / "yyjson.c", "-o", yyjson_object)
    run(zig, "c++", *CXX_FLAGS, "-I", simdjson, "-I", yyjson,
        "benchmarks/json_dom.cpp", simdjson / "simdjson.cpp", yyjson_object,
        rust_library, *rust_link_flags, "-o", binary)
    return binary


def datasets(simdjson):
    directory = BUILD / "datasets"
    (ROOT / directory).mkdir(exist_ok=True)
    for count in (1, 1_000, 25_000):
        path = directory / f"records-{count}.json"
        records = [
            {
                "id": index,
                "active": index % 3 == 0,
                "name": f"registro {index} · café",
                "text": 'delimitadores {[]} y comillas "escapadas"',
                "values": [index, -index / 8, None],
            }
            for index in range(count)
        ]
        data = json.dumps(records, separators=(",", ":"), ensure_ascii=False)
        (ROOT / path).write_bytes(data.encode("utf-8"))
        yield path
    yield simdjson / "jsonexamples/twitter.json"
    path = directory / "long-strings.json"
    text = ("texto largo con UTF-8 · café y delimitadores {[]} " * 256) + '\n"fin"'
    data = json.dumps([text] * 256, separators=(",", ":"), ensure_ascii=False)
    (ROOT / path).write_bytes(data.encode("utf-8"))
    yield path
    path = directory / "latin-text.json"
    text = "crème brûlée, corazón, café, piñata, Göteborg, São Paulo, île, déjà vu. "
    data = json.dumps([text * 128] * 256, ensure_ascii=False)
    (ROOT / path).write_bytes(data.encode("utf-8"))
    yield path
    path = directory / "cjk-emoji.json"
    text = "漢字とカタカナ 한국어 👩🏽‍🚀🌍 · café "
    data = json.dumps([text * 128] * 192, ensure_ascii=False)
    (ROOT / path).write_bytes(data.encode("utf-8"))
    yield path


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--zig", default="zig", help="ruta a Zig 0.15.2")
    parser.add_argument("--samples", type=int, choices=range(1, 1001), metavar="1..1000", default=15)
    parser.add_argument("--target-ms", type=int, choices=range(1, 1001), metavar="1..1000", default=40)
    parser.add_argument("--check", action="store_true", help="solo prueba los adaptadores")
    args = parser.parse_args()

    zig_version = run(args.zig, "version", capture=True)
    (ROOT / BUILD).mkdir(parents=True, exist_ok=True)
    simdjson = download("simdjson", "https://github.com/simdjson/simdjson.git")
    yyjson = download("yyjson", "https://github.com/ibireme/yyjson.git")
    rust_library, rust_link_flags, rust_target = build_rust_adapter()
    binary = build_benchmark(args.zig, simdjson, yyjson, rust_library, rust_link_flags)
    run(binary, "--check")
    if args.check:
        return

    rows = []
    adapters = ("simdjson", "yyjson", "ulp-scalar", "ulp-avx2", "ulp-index-scalar", "ulp-index-avx2")
    for index, path in enumerate(datasets(simdjson)):
        digest = hashlib.sha256((ROOT / path).read_bytes()).hexdigest()
        first = adapters[index % len(adapters)]
        output = run(binary, path, str(args.samples), str(args.target_ms), first, capture=True)
        rows.extend([[path.name, digest, first, *row] for row in csv.reader(output.splitlines())])

    result_path = ROOT / BUILD / "json-dom.csv"
    with result_path.open("w", encoding="utf-8", newline="") as result:
        table = csv.writer(result)
        table.writerow(["dataset", "sha256", "first_parser", "parser", "implementation", "bytes",
                        "median_batch_ns_per_doc", "p95_batch_ns_per_doc", "mib_per_s"])
        table.writerows(rows)
    metadata = {
        "platform": platform.platform(),
        "cpu": os.environ.get("PROCESSOR_IDENTIFIER") or platform.processor(),
        "architecture": platform.machine(),
        "logical_cpus": os.cpu_count(),
        "zig": zig_version,
        "cxx_flags": CXX_FLAGS,
        "python": platform.python_version(),
        "rustc": run("rustc", "--version", capture=True),
        "rust_target": rust_target,
        "samples": args.samples,
        "target_ms": args.target_ms,
        "references": REFERENCES,
    }
    (ROOT / BUILD / "environment.json").write_text(json.dumps(metadata, indent=2) + "\n", encoding="utf-8")
    print(result_path)


if __name__ == "__main__":
    main()
