"""Compare each incremental graph to a fresh index on a disposable OpenCode sample."""
import asyncio
from contextlib import closing
import json
import os
from pathlib import Path
import shutil
import sqlite3
import sys
import tempfile
import time

import psutil
from mcp import ClientSession, StdioServerParameters
from mcp.client.stdio import stdio_client


def snapshot(home):
    # Row IDs depend on indexing order. Compare exact origins, sites and destinations.
    with closing(sqlite3.connect(next(home.glob("*.db")))) as db:
        return set(db.execute("""
            select a.path,a.name,a.line,a.col,s.label,s.line,s.pos,b.path,b.name,b.line,b.col
            from semantic e join defs a on a.id=e.owner join defs b on b.id=e.dest
            join sites s on s.owner=e.owner and s.target=e.target and s.kind='call'
        """))


async def run(binary, project, home):
    env = {k: v for k, v in os.environ.items() if k in ("TUCK_TS_LSP", "TUCK_TSGO")}
    params = StdioServerParameters(command=str(binary), args=["--root", str(project), "serve"],
                                   env={**env, "TUCK_HOME": str(home)})
    async with stdio_client(params) as streams, ClientSession(*streams) as client:
        await client.initialize()

        async def call(name, **args):
            result = await client.call_tool("tuck_" + name, args)
            assert not result.isError, result
            return result.content[0].text

        before = await call("status")
        proc = next(p for p in psutil.Process().children() if p.exe() == str(binary))
        peak = 0

        async def monitor():
            nonlocal peak
            while True:
                rss = 0
                for child in [proc, *proc.children(recursive=True)]:
                    try:
                        rss += child.memory_info().rss
                    except psutil.NoSuchProcess:
                        pass
                peak = max(peak, rss)
                await asyncio.sleep(.02)

        clock = asyncio.create_task(monitor())
        start = time.perf_counter()
        try:
            await call("graph", path="src/host/engine/index.ts", symbol="startEngine", mode="callers")
        finally:
            clock.cancel()
        ms = round((time.perf_counter() - start) * 1000)
        after = await call("status")
        assert "lsp=ready" in after, after
        return dict(before=before, after=after, ms=ms, peak=round(peak / 2**20, 1),
                    end=round(proc.memory_info().rss / 2**20, 1))


async def check(binary, sample, folder):
    root = folder / "project"
    shutil.copytree(sample, root, symlinks=True, ignore=shutil.ignore_patterns(".git", "node_modules"))
    home = folder / "incremental"
    workspace = root / "tests/workspace-files.test.ts"
    lock = root / "src/host/workspace/coordination.ts"
    shared = root / "src/shared/protocol.ts"
    config = root / "tsconfig.json"
    assert all(f.is_file() and not f.is_symlink() and f.resolve().is_relative_to(root)
               for f in (workspace, lock, shared, config))
    initial = await run(binary, root, home)
    print("initial", json.dumps(initial), flush=True)
    assert len(snapshot(home)) > 0
    text = workspace.read_text()
    assert "index.lock.acquire(" in text
    original = lock.read_text()
    cases = [
        ("caller", workspace, text.replace("index.lock.acquire(", "index.lock.missing(", 1)),
        ("dependency", lock, "// position change\n" + original),
        ("delete", lock, None),
        ("restore", lock, original),
        ("shared", shared, "// position change\n" + shared.read_text()),
        ("config", config, config.read_text() + "\n"),
    ]
    for label, file, content in cases:
        if content is None:
            file.unlink()
        else:
            file.write_text(content)
        current = await run(binary, root, home)
        clean = folder / label
        rebuilt = await run(binary, root, clean)
        left, right = snapshot(home), snapshot(clean)
        print(label, json.dumps(dict(incremental=current, clean=rebuilt, missing=len(right-left),
                                     extra=len(left-right))), flush=True)
        assert left == right, (label, list(right-left)[:3], list(left-right)[:3])


if __name__ == "__main__":
    with tempfile.TemporaryDirectory() as tmp:
        asyncio.run(check(Path(sys.argv[1]).resolve(), Path(sys.argv[2]).resolve(), Path(tmp)))
