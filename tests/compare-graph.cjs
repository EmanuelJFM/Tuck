// Optional static comparison. Uses the TypeScript compiler API without running
// project code. Check JS/TS and CSS files in an isolated source snapshot.
const ts = require('typescript');
const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');
const { execFileSync } = require('node:child_process');
const assert = require('node:assert/strict');

const binary = path.resolve(process.argv[2]);
const root = path.resolve(process.argv[3]);
const files = new Set(fs.readdirSync(root, {recursive:true})
  .filter(f => /\.[mc]?[tj]sx?$|\.css$/.test(f))
  .filter(f => !f.split(path.sep).some(part => ['node_modules','dist','build','coverage','.git'].includes(part))));
const expected = new Map([...files].map(f => [f, new Set()]));
const unresolved = [];
let references = 0;
for (const f of files) {
  if (f.endsWith('.css')) continue;
  const absolute = path.join(root, f);
  const source = ts.createSourceFile(f, fs.readFileSync(absolute, 'utf8'), ts.ScriptTarget.Latest, true);
  function visit(node) {
    const spec = node.moduleSpecifier ||
      (ts.isCallExpression(node) && ['import','require'].includes(node.expression.getText(source)) && node.arguments[0]) ||
      (ts.isImportTypeNode(node) && node.argument.literal);
    if (spec && ts.isStringLiteralLike(spec) && spec.text.startsWith('.')) {
      const resolved = ts.resolveModuleName(spec.text, absolute, {
        moduleResolution:ts.ModuleResolutionKind.Bundler, allowJs:true, jsx:ts.JsxEmit.ReactJSX
      }, ts.sys).resolvedModule?.resolvedFileName;
      const to = path.relative(root, resolved || path.resolve(path.dirname(absolute),spec.text));
      if (files.has(to)) {
        references++;
        expected.get(f).add('-> ' + to);
        expected.get(to).add('<- ' + f);
      } else unresolved.push([f, spec.text]);
    }
    ts.forEachChild(node, visit);
  }
  visit(source);
}

const home = fs.mkdtempSync(path.join(os.tmpdir(),'tuck-compare-'));
const missing = [], additional = [];
let unique = 0;
try {
  for (const [f, wanted] of expected) {
    const actual = new Set();
    let cursor = 0;
    for (;;) {
      const result = execFileSync(binary, ['--root',root,'graph',f,'--cursor',String(cursor),'--budget','8000'],
        {encoding:'utf8',env:{...process.env,TUCK_HOME:home}}).trimEnd().split(/\r?\n/);
      const meta = result.pop();
      for (const row of result) actual.add(row.replace(/^(->|<-) \[[a-z,]+\] /,'$1 '));
      const next = /cursor=(\d+)/.exec(meta);
      if (!next) {
        assert(meta.includes('remaining=0'));
        assert.equal(actual.size,Number(/total=(\d+)/.exec(meta)[1]));
        break;
      }
      assert(Number(next[1]) > cursor);
      cursor = Number(next[1]);
    }
    for (const key of wanted) {
      if (key.startsWith('->')) unique++;
      if (!actual.has(key)) missing.push([f,key]);
    }
    for (const key of actual) if (!wanted.has(key) && key.startsWith('->')) additional.push([f,key]);
  }
} finally {
  fs.rmSync(home,{recursive:true,force:true});
}
console.log(JSON.stringify({files:files.size, references, unique, unresolved, missing, additional}, null, 2));
if (missing.length || unresolved.length) process.exitCode = 1;
