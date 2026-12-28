"""Mixed-project checks using the public MCP interface only."""
import asyncio
from pathlib import Path
import sys
import tempfile

from mcp import ClientSession, StdioServerParameters
from mcp.client.stdio import stdio_client


# path, source, caller, callee
cases = [
    ("App.cs", "class App { void Entry(){ this.Save(); } void Save(){} }", "App.Entry", "App.Save"),
    ("worker.go", """package core
type Storage struct{}
func (s *Storage) Save(){}
func (s *Storage) Entry(){s.Save()}""", "Storage.Entry", "Storage.Save"),
    ("core.rs", """struct Cache;
impl Cache {
    fn save(&self) {}
    fn entry(&self) { self.save(); }
}""", "Cache.entry", "Cache.save"),
    ("Test.java", """package fixtures;
class Test { void entry(){ save(); } void save(){} }""", "Test.entry", "Test.save"),
    ("Invoice.php", """<?php
namespace Billing;
class Invoice { function entry(){ $this->save(); } function save(){} }
""", "Invoice.entry", "Invoice.save"),
    ("Panel.vue", """<template><b @click="entry()">visibleTemplate</b></template>
<script setup lang="ts">
import { helper } from './util'
const save = (x: number) => helper(x)
function entry(){ save(1) }
</script>
<style>.visibleStyle{color:red}</style>""", "entry", "save"),
    ("App.tsx", "function save(){return 1} export function Entry(){return <p>{save()}</p>}", "Entry", "save"),
    ("View.jsx", "const save = () => 2; export const Entry = () => <span>{save()}</span>", "Entry", "save"),
    ("mod.py", "class Pg:\n    def save(self): pass\n    def entry(self): self.save()", "Pg.entry", "Pg.save"),
    ("mod.rb", "class Job\n def save()\n end\n def entry()\n save()\n end\nend", "Job.entry", "Job.save"),
    ("mod.c", "void save(){} void entry(){save();}", "entry", "save"),
    ("mod.cpp", "void save(){} void entry(){save();}", "entry", "save"),
]


async def run(binary, folder):
    root = folder / "project"
    root.mkdir()

    def put(name, source):
        (root / name).write_text(source, encoding="utf-8")

    for path, source, *_ in cases:
        put(path, source)
    (root / "src/bin").mkdir(parents=True)
    put("src/bin/start.rs", "fn main(){boot()} fn boot(){}")
    put("lib.rs", "mod core;")
    put("cache.rs", "struct Store<T>(T); impl<T> Store<T> { fn get(&self){} fn load(&self){self.get()} }")
    put("extra.go", "package core\nfunc Helper(){}")
    put("caller.go", "package core\nfunc Caller(){Helper()}")
    put("external.go", "package other\nfunc Helper(){}")
    put("util.ts", "export function helper(x:number){ return x }")
    put("Host.vue", '<script src="./util.ts"></script>')
    put("Root.ts", "import Panel from './Panel.vue'")
    put("Two.vue", """<!-- <script>function ghost(){}</script> -->
<script>export function oldApi(){}</script>
<script setup lang='tsx'>const Render = () => <p>Hello</p></script>""")
    put("Markup.vue", '<template>function ghost(){}</template><style>.ignore{}</style>')
    put("init.php", "<?php function bootstrap(){}")
    put("Use.php", r"""<?php
namespace Shared;
use Billing\Invoice as Doc;
require_once __DIR__ . '/init.php';
function make(){ return new Doc(); }""")
    put("Use.java", "package other; import fixtures.Test; class Use { void create(){ new Test(); } }")
    put("Over.java", "class Over { void f(int i){} void f(){} void g(){f();} }")
    put("Mixed.vue", '<script setup>function save(){} function run(){save()}</script>')
    for name in ("Dockerfile", "Makefile", "app.kt", "main.swift", "main.dart", "Page.svelte",
                 "theme.scss", "run.sh", "service.proto", "lib.ex", "controller.scala", "lib.lua"):
        put(name, "searchableToken")
    put("credentials.php", "notIndexableToken")
    put("broken.go", "package app\nfunc broken( { // incompleteToken")
    put("binary.rs", "notIndexableToken\x00")
    put("unknown.xyz", "notIndexableToken")
    put(".tuckignore", "ignored.vue\n")
    put("ignored.vue", "<template>notIndexableToken</template>")
    params = StdioServerParameters(command=str(binary), args=["--root", str(root), "serve"],
                                   env={"TUCK_HOME": str(folder / "data"), "TUCK_LSP": "off"})
    async with stdio_client(params) as streams, ClientSession(*streams) as client:
        await client.initialize()

        async def tool(name, **args):
            r = await client.call_tool("tuck_" + name, args)
            assert not r.isError, (args, r)
            return r.content[0].text

        async def graph(path, mode="symbols", symbol=None):
            args = dict(path=path, mode=mode)
            if symbol:
                args["symbol"] = symbol
            return await tool("graph", **args)

        print(await tool("status"))
        for path, source, caller, callee in cases:
            text = await tool("read", path=path)
            assert source.splitlines()[0] in text, (path, text)
            symbols = await graph(path)
            assert caller in symbols and callee in symbols, (path, symbols)
            calls = await graph(path, "calls", caller)
            assert callee in calls, (path, calls)
            assert caller in await graph(path, "callers", callee), path
            assert path in await tool("search", query=caller.split(".")[-1]), path
        assert "reindexed=0" in await tool("status")
        assert "boot" in await graph("src/bin/start.rs", "calls", "main")
        assert "Store.get" in await graph("cache.rs", "calls", "Store.load")
        assert "core.rs" in await graph("lib.rs", "files")
        assert "extra.go:2 Helper" in await graph("caller.go", "calls", "Caller")
        assert "5 entry fn" in await graph("Panel.vue")
        assert "util.ts:1 helper" in await graph("Panel.vue", "calls", "save")
        assert "visibleTemplate" in await tool("read", path="Panel.vue")
        assert "Panel.vue" in await tool("context", query="visibleStyle")
        assert "util.ts" in await graph("Host.vue", "files")
        assert "Panel.vue" in await graph("Root.ts", "files")
        both = await graph("Two.vue")
        assert "2 oldApi" in both and "3 Render" in both and "ghost" not in both, both
        assert "NO_SYMBOLS" in await graph("Markup.vue")
        assert "save" in await graph("Mixed.vue", "calls", "run")
        php = await graph("Use.php", "files")
        assert "Invoice.php" in php and "init.php" in php, php
        assert "Invoice.php" in await graph("Use.php", "calls", "make")
        assert "Test.java" in await graph("Use.java", "files")
        assert "Test.java" in await graph("Use.java", "calls", "Use.create")
        assert "NO_RESOLVED_EDGES" in await graph("Over.java", "calls", "Over.g")
        assert "f ?" in await graph("Over.java", "unresolved", "Over.g")
        assert "No matches" in await tool("search", query="notIndexableToken")
        assert "broken.go" in await tool("search", query="incompleteToken")
        assert len((await tool("search", query="searchableToken")).splitlines()) == 12
        put("Panel.vue", "<template>updated</template>")
        (root / "Invoice.php").unlink()
        assert "reindexed=1" in await tool("status")
        assert "NO_SYMBOLS" in await graph("Panel.vue")
        assert "Invoice.php" not in await graph("Use.php", "files")
        assert "NO_RESOLVED_EDGES" in await graph("Use.php", "calls", "make")
        assert "Panel.vue" not in await graph("util.ts", "files")
        print("MCP language checks passed")


if __name__ == "__main__":
    with tempfile.TemporaryDirectory() as tmp:
        asyncio.run(run(Path(sys.argv[1]).resolve(), Path(tmp)))
