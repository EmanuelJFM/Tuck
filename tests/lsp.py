"""Local stdio integration. Expects tsgo or typescript-language-server on PATH."""
import asyncio
import os
import pathlib
import sys
import tempfile

from mcp import ClientSession, StdioServerParameters
from mcp.client.stdio import stdio_client


async def verify():
    binary = pathlib.Path(sys.argv[1]).resolve()
    with tempfile.TemporaryDirectory() as folder:
        root = pathlib.Path(folder) / 'tuck test ñ'
        root.mkdir()
        (root / "tsconfig.json").write_text('{"compilerOptions":{"target":"ES2022"}}')
        service = root / "service.ts"
        service.write_text("export class Api { submit(){} }\nexport function getApi(){return new Api()}")
        (root / "entry.ts").write_text(
            "import {getApi} from './service'\n"
            "export function send(){const a=getApi();const s='😀';a.submit()}\n"
            "export function local(){ getApi() }", encoding="utf-8")
        env = {k:v for k,v in os.environ.items() if k in ('TUCK_TS_LSP','TUCK_TSGO')}
        env["TUCK_HOME"] = folder
        params = StdioServerParameters(command=str(binary),args=["--root",str(root),"serve"],env=env)
        async with stdio_client(params) as streams, ClientSession(*streams) as client:
            await client.initialize()

            async def status():
                return (await client.call_tool("tuck_status",{})).content[0].text

            async def graph(path="entry.ts", symbol="send", mode="calls"):
                r = await client.call_tool("tuck_graph",dict(path=path,symbol=symbol,mode=mode))
                assert not r.isError, r
                return r.content[0].text

            assert "getApi" in await graph(symbol="local")
            invalid = await client.call_tool("tuck_graph",dict(path="entry.ts",symbol="send@100",mode="callers"))
            assert invalid.isError
            initial = await status()
            assert "lsp=pending" in initial, initial
            first = await graph()
            info = await status()
            print(info)
            assert "Api.submit" in first and "lsp=ready" in info, first
            assert "send" in await graph("service.ts","Api.submit","callers")
            assert "submit" not in await graph(mode="unresolved")
            # A separate agent can explicitly opt out even after caching.
            offline = StdioServerParameters(command=str(binary),args=params.args,
                                            env={**env,"TUCK_LSP":"off"})
            async with stdio_client(offline) as pipes, ClientSession(*pipes) as other:
                await other.initialize()
                args = dict(path="entry.ts", symbol="send", mode="unresolved")
                response = await other.call_tool("tuck_graph", args)
                assert not response.isError and "submit" in response.content[0].text
            (root / "README.md").write_text("updated docs")
            assert "lsp=ready" in await status()
            service.write_text("export function getApi(){return {}}")
            assert "lsp=pending" in await status()
            assert "submit" not in await graph()
            assert "submit" in await graph(mode="unresolved")


asyncio.run(verify())
