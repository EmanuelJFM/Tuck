"""Compare raw response text against reading the matching file. Optional tiktoken."""
import argparse
import pathlib
import subprocess
import tempfile
import os
import tiktoken

parser = argparse.ArgumentParser()
parser.add_argument("binary", type=pathlib.Path)
parser.add_argument("root", type=pathlib.Path)
parser.add_argument("cases", nargs="+", help="symbol=relative/path")
args = parser.parse_args()
enc = tiktoken.get_encoding("o200k_base")
total = tokens = hits = 0
with tempfile.TemporaryDirectory() as cache:
    for case in args.cases:
        symbol, path = case.split("=", 1)
        source = (args.root / path).read_text(encoding="utf8")
        result = subprocess.check_output([args.binary.resolve(), "--root", args.root,
                                          "context", symbol], encoding="utf8",
                                         env=dict(os.environ, TUCK_HOME=cache))
        size = len(enc.encode_ordinary(source))
        used = len(enc.encode_ordinary(result))
        hit = str(pathlib.Path(path)) + ":" in result and symbol in result
        print(symbol, size, used, hit)
        hits += hit
        total += size
        tokens += used
print("hits", hits, "of", len(args.cases), "source", total, "context", tokens,
      "reduction %", round(100*(1-tokens/total), 2))
