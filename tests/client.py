"""Optional integration check using the Python MCP SDK."""
import asyncio, pathlib, sys, tempfile
from mcp import ClientSession, StdioServerParameters
from mcp.client.stdio import stdio_client


async def check():
    with tempfile.TemporaryDirectory() as directory:
        root = pathlib.Path(directory) / "project"
        root.mkdir()
        (root / "invoice.js").write_text("class InvoiceService {}")
        params = StdioServerParameters(command=str(pathlib.Path(sys.argv[1]).resolve()),
            args=["--root", str(root), "serve"], env={"TUCK_HOME":directory})
        for i in range(2):
            async with stdio_client(params) as streams, ClientSession(*streams) as client:
                await client.initialize()
                assert len((await client.list_tools()).tools) == 7
                if i == 0:
                    saved = await client.call_tool("tuck_remember", {"note":"Invoice requires decimal"})
                    assert not saved.isError
                else:
                    response = await client.call_tool("tuck_context", {"query":"Invoice"})
                    text = response.content[0].text
                    assert "decimal" in text and "InvoiceService" in text
                    print(text)
                    args = {"query":"Invoice", "dedupe":True}
                    async def context():
                        return (await client.call_tool("tuck_context", args)).content[0].text
                    assert await context() == text
                    assert await context() == "Unchanged"
                    (root / "invoice.js").write_text("class InvoiceUpdatedService {}")
                    assert "Updated" in await context()
                    for n in range(10):
                        (root / f"consumer{n}.ts").write_text("import './invoice.js'")
                    (root / "run.ts").write_text("function foo(){} function bar(){foo();}")
                    result = await client.call_tool("tuck_graph", {"path":"run.ts","symbol":"foo","mode":"callers"})
                    assert not result.isError and "bar" in result.content[0].text
                    records = []
                    for _ in range(10):
                        page = await client.call_tool("tuck_graph", {
                            "path": "./invoice.js", "budget": 32, "cursor": len(records)})
                        assert not page.isError
                        *rows, meta = page.content[0].text.splitlines()
                        assert len(page.content[0].text.encode()) <= 96
                        records.extend(rows)
                        if "remaining=0" in meta:
                            break
                        assert f"cursor={len(records)}" in meta
                    assert records == [f"<- consumer{n}.ts" for n in range(10)]
                    invalid = await client.call_tool("tuck_graph", {"path":"unknown.ts"})
                    assert invalid.isError and invalid.content[0].text == "NOT_FOUND"


asyncio.run(check())
