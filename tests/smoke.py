import json, os, pathlib, subprocess, sys, tempfile, unittest

binary = pathlib.Path(sys.argv.pop(1)).resolve()


class Tuck(unittest.TestCase):
    def rejected(self, reason, *args):
        result = subprocess.run([binary, "--root", self.root, *args], env=self.env,
                                capture_output=True, encoding="utf8")
        self.assertNotEqual(result.returncode, 0)
        self.assertIn(reason, result.stderr)

    def test_01_scoped_types(self):
        for outer in ("Editor", "Sidecar"):
            (self.root / (outer + ".cs")).write_text(
                f"namespace Tests {{ class {outer} {{ private class Factory {{}} "
                "Factory value = new Factory(); } }")
            self.assertIn("NO_EDGES", self.cli("graph", outer + ".cs"))
        self.assertIn("NO_EDGES", self.cli("graph", "Editor.cs"))
        (self.root / "A.cs").write_text("namespace A; public class Service {}")
        (self.root / "B.cs").write_text("namespace B { public class Service {} }")
        (self.root / "Use.cs").write_text("using A; namespace C { class App { Service field; } }")
        result = self.cli("graph", "Use.cs")
        self.assertIn("-> A.cs", result)
        self.assertNotIn("B.cs", result)

    def test_02_03_secret_classes(self):
        (self.root / "SecretStorageService.cs").write_text("class SecretStorageService {}")
        (self.root / "DpapiSecretCipher.cs").write_text("class DpapiSecretCipher {}")
        (self.root / "Package.cs").write_text(
            "class Package { SecretStorageService storage; DpapiSecretCipher cipher; }")
        for path in ["secrets.json", "credentials.js", "appsettings.json", "secrets.ts"]:
            (self.root / path).write_text("sentinel")
            self.rejected("EXCLUDED", "graph", path)
        self.assertIn("No matches", self.cli("context", "sentinel"))
        result = self.cli("graph", "Package.cs")
        for name in ("SecretStorageService.cs", "DpapiSecretCipher.cs"):
            self.assertIn("-> " + name, result)
            self.assertIn("<- Package.cs", self.cli("graph", name))

    def test_04_05_pages(self):
        (self.root / "base.ts").write_text("export const base = 1")
        names = [f"consumer{i:03}.ts" for i in range(270)]
        for name in names:
            (self.root / name).write_text("import './base'")
        records = []
        for budget in [32, 40] + [300] * 12:
            result = self.cli("graph", "base.ts", "--budget", str(budget),
                              "--cursor", str(len(records))).rstrip()
            self.assertLessEqual(len(result.encode()), budget * 3)
            *lines, meta = result.splitlines()
            counts = dict(pair.split("=") for pair in meta.split())
            self.assertEqual(int(counts["total"]), len(names))
            self.assertEqual(int(counts["returned"]), len(lines))
            records.extend(lines)
            self.assertEqual(int(counts["remaining"]), len(names) - len(records))
            if not int(counts["remaining"]):
                break
            self.assertEqual(int(counts["cursor"]), len(records))
        self.assertEqual(records, ["<- " + name for name in names])
        self.rejected("INVALID_CURSOR", "graph", "base.ts", "--cursor", "999")
        long_name = "á" * 50 + ".ts"
        (self.root / long_name).write_text("import './base'")
        msg = self.cli("graph", "base.ts", "--budget", "32", "--cursor", "270")
        self.assertIn("BUDGET_TOO_SMALL", msg)
        self.assertIn("cursor=270", msg)
        self.assertIn(long_name, self.cli("graph", "base.ts", "--cursor", "270",
                                         "--budget", msg.split("min=")[1].split()[0]))

    def test_06_09_10_resolution(self):
        sub = self.root / "engine"
        sub.mkdir()
        (sub / "index.ts").write_text("export const a = 1")
        (self.root / "use.ts").write_text(
            "import type {A} from './engine'; import {a} from './engine';")
        expected = self.cli("graph", "engine/index.ts")
        self.assertIn("total=1", expected)
        self.assertIn("[module,type] use.ts", expected)
        for path in ("engine", "./engine/index.ts", "engine/../engine", r"engine\index.ts"):
            self.assertEqual(expected, self.cli("graph", path))
        self.rejected("INVALID_PATH", "graph", "../escape")
        self.rejected("NOT_FOUND", "graph", "missing.js")
        (sub / "other.xyz").write_text("text")
        self.rejected("UNSUPPORTED", "graph", "engine/other.xyz")
        (sub / "index.ts").unlink()
        self.rejected("NO_INDEX_MODULE", "graph", "engine")

    def test_07_development_and_runtime(self):
        for ext, decl in [("mjs", "mts"), ("cjs", "cts")]:
            runtime, types = "lib." + ext, "lib.d." + decl
            (self.root / "main.ts").write_text(f"import './{runtime}'")
            (self.root / runtime).write_text("export const version=1")
            self.assertIn("-> " + runtime, self.cli("graph", "main.ts"))
            (self.root / types).write_text("export declare const version: number;")
            self.assertIn("<- [type] main.ts", self.cli("graph", types))
            self.assertIn("-> [type] " + types, self.cli("graph", "main.ts"))
            (self.root / types).unlink()
            self.assertIn("total=1", self.cli("graph", "main.ts"))

    def test_08_assets(self):
        (self.root / "tests").mkdir()
        (self.root / "tests" / "check.ts").write_text(
            "build({ entryPoints: ['app.tsx'] }); fs.readFileSync('styles.css');"
            "console.log('unused.css');")
        for name in ("app.tsx", "styles.css", "unused.css"):
            (self.root / name).touch()
        result = self.cli("graph", "tests/check.ts")
        self.assertIn("-> [build] app.tsx", result)
        self.assertIn("-> [resource] styles.css", result)
        self.assertNotIn("unused.css", result)

    def test_graph(self):
        main = self.root / "main.ts"
        main.write_text("import { run } from './lib';")
        self.assertIn("NO_EDGES", self.cli("graph", "main.ts"))
        lib = self.root / "lib.ts"
        lib.write_text("export function run() {}")
        self.assertIn("-> lib.ts", self.cli("graph", "main.ts"))
        self.assertIn("<- main.ts", self.cli("graph", "lib.ts"))
        main.write_text("export const a = 1")
        self.assertIn("NO_EDGES", self.cli("graph", "lib.ts"))
        main.write_text("const l = require('./lib')")
        self.assertIn("-> lib.ts", self.cli("graph", "main.ts"))
        lib.unlink()
        self.assertIn("NO_EDGES", self.cli("graph", "main.ts"))

    def test_cs(self):
        (self.root / "Api.cs").write_text("class Api { IBilling service; }")
        (self.root / "Lib.cs").write_text("interface IBilling {}")
        self.assertIn("-> Lib.cs", self.cli("graph", "Api.cs"))
        self.assertIn("<- Api.cs", self.cli("graph", "Lib.cs"))

    def test_stale(self):
        path = self.root / "file.ts"
        path.write_text("export const data = 1")
        note = "Decision: no Stripe"
        self.cli("pin", path.name, note)
        self.assertIn(note, self.cli("context", "Stripe"))
        path.write_text("export const data = 100")
        self.assertNotIn(note, self.cli("context", "Stripe"))
        self.assertIn(note, self.cli("stale"))
        self.cli("pin", path.name, note)
        self.assertIn(note, self.cli("context", "Stripe"))
        path.unlink()
        self.assertIn(note, self.cli("stale"))
        self.cli("forget", note)
        self.assertNotIn(note, self.cli("stale"))

    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.root = pathlib.Path(folder.name) / "project"
        self.root.mkdir()
        self.env = dict(os.environ, TUCK_HOME=str(self.root.parent / "store"))

    def cli(self, *args):
        return subprocess.check_output([binary, "--root", self.root, *args],
                                       env=self.env, encoding="utf8")

    def test_incremental(self):
        path = self.root / "service.ts"
        path.write_text("export class InvoiceService {}")
        self.assertIn("reindexed=1", self.cli("index"))
        self.assertIn("InvoiceService", self.cli("search", "invoice"))
        self.assertIn("reindexed=0", self.cli("status"))
        path.write_text("export class Billing {}")
        self.assertIn("No matches", self.cli("context", "InvoiceService"))
        self.assertIn("Billing", self.cli("read", path.name))
        path.unlink()
        self.assertIn("files=0", self.cli("status"))
        self.assertIn("No matches", self.cli("context", "Billing"))

    def test_exclusions(self):
        (self.root / ".gitignore").write_text("ignored.js\n")
        (self.root / ".tuckignore").write_text("other.ts\n")
        for name in ["ignored.js", "other.ts", ".env", "credentials.json", "key.pem"]:
            (self.root / name).write_text("sensitive")
        if os.name != "nt":
            (self.root / "link.js").symlink_to(self.root / "ignored.js")
        self.assertIn("files=0", self.cli("index"))
        self.rejected("INVALID_PATH", "read", "../outside")

    def test_notes(self):
        for _ in range(2):
            self.cli("remember", "Facturas usan SQLite")
        self.assertIn("notes=1", self.cli("status"))
        self.assertIn("SQLite", self.cli("context", "facturas"))
        self.root = self.root / "other"
        self.root.mkdir()
        self.assertIn("notes=0", self.cli("status"))

    def test_protocol(self):
        (self.root / "App.cs").write_text("class Invoice {}\n" + "é"*400, encoding="utf8")
        messages = [
            ("initialize", {"protocolVersion":"2025-06-18"}),
            ("notifications/initialized", {}),
            ("tools/list", {}),
            ("tools/call", {"name":"tuck_read","arguments":{"path":"App.cs","budget":32}}),
            ("tools/call", {"name":"tuck_context","arguments":{"query":"Invoice","budget":0}}),
            ("tools/call", {"name":"tuck_remember","arguments":{"note":"Invoice uses decimal"}})
        ]
        data = ""
        for i, (method, params) in enumerate(messages):
            req = dict(jsonrpc="2.0", method=method, params=params)
            if i != 1:
                req["id"] = i
            data += json.dumps(req)+"\n"
        output = subprocess.check_output([binary, "--root", self.root, "serve"],
                                         env=self.env,input=data,encoding="utf8")
        init, tools, read, bad, saved = [json.loads(s)["result"] for s in output.splitlines()]
        self.assertEqual(init["protocolVersion"],"2025-06-18")
        self.assertEqual(len(tools["tools"]),7)
        text = read["content"][0]["text"]
        self.assertIn("Invoice", text)
        self.assertLessEqual(len(text.encode()),96)
        self.assertTrue(bad["isError"])
        self.assertFalse(saved["isError"])
        self.assertIn("decimal",self.cli("context","Invoice"))


unittest.main()
