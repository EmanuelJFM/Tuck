"""Compare Tuck MCP direct calls with a TypeScript snapshot. No sources leave the machine."""
import asyncio
import json
import pathlib
import os
import sys
import tempfile
import time
import statistics

import psutil
import tiktoken
from mcp import ClientSession, StdioServerParameters
from mcp.client.stdio import stdio_client


async def audit(binary, root, reference, home):
    encoder = tiktoken.get_encoding("o200k_base")
    params = StdioServerParameters(command=str(binary), args=["--root", str(root), "serve"],
                                   env={"TUCK_HOME":home,**{k:v for k,v in os.environ.items() if k in ("TUCK_LSP","TUCK_TSGO","TUCK_TS_LSP")}})
    async with stdio_client(params) as streams, ClientSession(*streams) as client:
        await client.initialize()
        async def tool(name, **args):
            result = await client.call_tool("tuck_" + name, args)
            text = result.content[0].text
            if result.isError:
                raise ValueError(text)
            return text

        print(await tool("status"), file=sys.stderr)
        proc = next(p for p in psutil.Process().children() if p.exe() == str(binary))
        data = {"tools_tokens":len(encoder.encode_ordinary((await client.list_tools()).model_dump_json(exclude_none=True)))}
        times = []
        # Fixed file-level control shared with 0.3.
        for _ in range(25):
            start = time.perf_counter()
            await tool("graph", path=reference[0]["site"][0])
            times.append(1000*(time.perf_counter()-start))
        data["median_file_ms"]=round(statistics.median(times),2)
        data["rss_index_kib"]=proc.memory_info().rss//1024
        async def monitor():
            while True:
                rss = 0
                for child in [proc,*proc.children(recursive=True)]:
                    try:
                        rss += child.memory_info().rss
                    except psutil.NoSuchProcess:
                        pass
                data["tree_peak_kib"] = max(data.get("tree_peak_kib",0),rss//1024)
                await asyncio.sleep(0.025)

        if "--baseline" not in sys.argv:
            task = asyncio.create_task(monitor())
            path,line,name = reference[0]["site"]
            start=time.perf_counter()
            await tool("graph",path=path,mode="callers",symbol=f"{name}@{line}:{reference[0]['col']}")
            data["cold_ms"]=round((time.perf_counter()-start)*1000,1)
            data["status"]=await tool("status")
            hits = total = returned = 0
            errors, extra, missed = [], [], []
            for case in reference:
                path,line,name = case["site"]
                expected = set(map(tuple,case["targets"]))
                total += len(expected)
                result = set()
                cursor = 0
                while True:
                    try:
                        text=await tool("graph",path=path,symbol=f"{name}@{line}:{case['col']}",mode="calls",
                                        budget=8000,cursor=cursor)
                    except ValueError as exc:
                        errors.append([case["site"], str(exc)])
                        break
                    if text == "NO_RESOLVED_EDGES":
                        break
                    *rows,meta = text.splitlines()
                    for row in rows:
                        _,address=row.split(" ",1)
                        location,target=address.rsplit(" ",1)
                        f,n=location.rsplit(":",1)
                        result.add((path if f=="." else f,int(n),target.split(".")[-1]))
                    if "cursor=" not in meta:
                        break
                    nxt=int(meta.split("cursor=")[1])
                    assert nxt>cursor
                    cursor=nxt
                hits += len(expected & result)
                returned += len(result)
                missed.extend([case["site"],t] for t in sorted(expected-result))
                extra.extend([case["site"],t] for t in sorted(result-expected))
            task.cancel()
            data.update(cases=len(reference),hits=hits,expected=total,returned=returned,
                        missed=missed,extra=extra,errors=errors)
        data["rss_end_kib"]=proc.memory_info().rss//1024
        status=pathlib.Path(f"/proc/{proc.pid}/status")
        if status.exists():
            data["peak_kib"]=int(status.read_text().split("VmHWM:")[1].split()[0])
        return data


if __name__ == "__main__":
    binary,root,reference = [pathlib.Path(p).resolve() for p in sys.argv[1:4]]
    with tempfile.TemporaryDirectory() as home:
        print(json.dumps(asyncio.run(audit(binary,root,json.loads(reference.read_text()),home))))
