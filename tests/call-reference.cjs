// Build an independent reference for named functions/methods. Does not execute project code.
const ts = require('typescript');
const fs = require('node:fs');
const path = require('node:path');
const root = path.resolve(process.argv[2]);
const names = fs.readdirSync(root,{recursive:true})
  .filter(f => /\.[cm]?[jt]sx?$/.test(f) && !f.split(path.sep).some(s=>['node_modules','coverage','dist','build','.git'].includes(s)))
  .map(f => path.join(root,f));
const program = ts.createProgram(names, {
  moduleResolution:ts.ModuleResolutionKind.Bundler, target:ts.ScriptTarget.ES2022,
  module:ts.ModuleKind.ESNext, jsx:ts.JsxEmit.ReactJSX, allowJs:true, types:[], skipLibCheck:true
});
const checker = program.getTypeChecker();
const files = new Set(names);
const cases = [];
function label(node) {
  if (ts.isMethodDeclaration(node) || ts.isFunctionDeclaration(node) ||
      ts.isInterfaceDeclaration(node) || ts.isClassDeclaration(node) ||
      ts.isMethodSignature(node)) return node.name;
  if ((ts.isArrowFunction(node)||ts.isFunctionExpression(node)) &&
      (ts.isVariableDeclaration(node.parent)||ts.isPropertyDeclaration(node.parent))) return node.parent.name;
}
function ref(n) {
  if (!n) return;
  const source=n.getSourceFile();
  if (!files.has(source.fileName)) return;
  const name=label(n);
  if (!name || !ts.isIdentifier(name)) return;
  const line=source.getLineAndCharacterOfPosition(name.getStart()).line+1;
  return [path.relative(root,source.fileName),line,name.text];
}
for (const file of names) {
  const source=program.getSourceFile(file);
  if (!source || source.isDeclarationFile) continue;
  function visit(node,owner) {
    if (ts.isFunctionLike(node) && node.body && label(node)) {
      const site=ref(node);
      if (site) {
        const pos=label(node).getStart();
        const start=source.getLineStarts()[site[1]-1];
        owner={site,col:Buffer.byteLength(source.text.slice(start,pos))+1,targets:[]};
        cases.push(owner);
      }
    }
    if (owner && (ts.isCallExpression(node)||ts.isNewExpression(node))) {
      const sig=checker.getResolvedSignature(node);
      let decl=sig?.declaration;
      if (ts.isNewExpression(node)) {
        // Attribute an inherited constructor to the class being instantiated.
        const constructed = checker.getTypeAtLocation(node).symbol?.valueDeclaration;
        if (constructed && ts.isClassDeclaration(constructed)) decl=constructed;
        else if (decl && ts.isConstructorDeclaration(decl)) decl=decl.parent;
      }
      const dst=ref(decl);
      if (dst) owner.targets.push(dst);
    }
    ts.forEachChild(node,child=>visit(child,owner));
  }
  visit(source);
}
process.stdout.write(JSON.stringify(cases));
