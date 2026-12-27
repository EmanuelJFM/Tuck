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

            # Two disjoint subgraphs. The first reaches a method via a type-only
            # import, a re-export and a cycle. Only the selected class changes.
            api = root / "api.ts"
            api.write_text("export class One { submit(){} }\nexport class Two { submit(){} }")
            types = root / "types.ts"
            def choose(name):
                types.write_text(f"export type {{ {name} as Current }} from './api'\n"
                                 "import type { Loop } from './service'\n")
            choose("One")
            service.write_text("import type {Current} from './types'\n"
                               "export type Loop = unknown\n"
                               "export function getApi():Current { throw 0 }")
            side = root / "side.ts"
            side.write_text("export class Side { notify(){} }\n"
                            "function make(){return new Side()}\n"
                            "export function push(){const x=make();x.notify()}")
            assert "One.submit" in await graph()
            assert "Side.notify" in await graph("side.ts", "push")
            initial = await status()
            assert "resolved=2/2 batch=2" in initial, initial

            choose("Two")
            # A cached direct lookup must not start a server for pending work elsewhere.
            assert "Side.notify" in await graph("side.ts", "push")
            partial = await status()
            assert "lsp=pending resolved=1/1 batch=0" in partial, partial
            assert "Two.submit" in await graph()
            assert "resolved=2/2 batch=1" in await status()
            assert "send" not in await graph("api.ts", "One.submit", "callers")
            assert "send" in await graph("api.ts", "Two.submit", "callers")

            types.unlink()
            assert "resolved=1/1" in await status()
            assert "submit" not in await graph()
            assert "resolved=1/2 batch=1" in await status()
            choose("One")
            assert "One.submit" in await graph()
            assert "resolved=2/2 batch=1" in await status()
            (root / "README.md").unlink()
            assert "lsp=ready" in await status()
            (root / "tsconfig.json").write_text('{"compilerOptions":{"strict":true}}')
            assert "lsp=pending resolved=0/0" in await status()
            assert "Side.notify" in await graph("side.ts", "push")
            assert "resolved=2/2 batch=2" in await status()
            # Deleting global input must invalidate even if it defined no call sites.
            ambient = root / "global.d.ts"
            ambient.write_text("declare const version: string")
            assert "resolved=0/0" in await status()
            assert "One.submit" in await graph()
            ambient.unlink()
            assert "resolved=0/0" in await status()


asyncio.run(verify())
