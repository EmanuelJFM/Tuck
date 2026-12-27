import json, os, pathlib, subprocess, sys, tempfile, unittest

binary = pathlib.Path(sys.argv.pop(1)).resolve()


class Tuck(unittest.TestCase):
    def test_graph(self):
        main = self.root / "main.ts"
        main.write_text("import { run } from './lib';")
        self.assertIn("No matches", self.cli("graph", "main.ts"))
        lib = self.root / "lib.ts"
        lib.write_text("export function run() {}")
        self.assertIn("-> lib.ts", self.cli("graph", "main.ts"))
        self.assertIn("<- main.ts", self.cli("graph", "lib.ts"))
        main.write_text("export const a = 1")
        self.assertIn("No matches", self.cli("graph", "lib.ts"))
        main.write_text("const l = require('./lib')")
        self.assertIn("-> lib.ts", self.cli("graph", "main.ts"))
        lib.unlink()
        self.assertIn("No matches", self.cli("graph", "main.ts"))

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
        self.assertIn("No matches", self.cli("read", "../outside"))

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
