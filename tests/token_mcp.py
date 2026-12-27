"""Measure response text for a fixed set of symbol lookups via MCP stdio."""
import asyncio
import pathlib
import sys
import tempfile

import tiktoken
from mcp import ClientSession, StdioServerParameters
from mcp.client.stdio import stdio_client


async def run(binary, root, home, cases):
    encoder = tiktoken.get_encoding("o200k_base")
    params = StdioServerParameters(command=str(binary), args=["--root", str(root), "serve"],
                                   env={"TUCK_HOME": home})
    async with stdio_client(params) as streams, ClientSession(*streams) as client:
        await client.initialize()
        total = 0
        for case in cases:
            path, symbol = case.split("#")
            if "--baseline" in sys.argv:
                response = await client.call_tool("tuck_context", {"query":symbol.split(".")[-1]})
            else:
                response = await client.call_tool("tuck_graph", {"path":path,"symbol":symbol,"mode":"calls"})
            text = response.content[0].text
            if response.isError or text.startswith("NO_") or "cursor=" in text:
                raise ValueError(text)
            tokens = len(encoder.encode_ordinary(text))
            print(case, tokens)
            total += tokens
        print("total", total)


if __name__ == "__main__":
    with tempfile.TemporaryDirectory() as home:
        asyncio.run(run(pathlib.Path(sys.argv[1]).resolve(), pathlib.Path(sys.argv[2]).resolve(),
                        home, [c for c in sys.argv[3:] if c != "--baseline"]))
