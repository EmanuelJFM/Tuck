//! Optional, local TypeScript/JavaScript LSP enrichment. The server lives only
//! for a bounded batch; only verified edges survive the process.
use anyhow::{bail, ensure, Context, Result};
use rusqlite::{params, Connection, OptionalExtension};
use serde_json::{json, Value};
use std::{
    env, fs,
    io::{BufRead, BufReader, Read, Write},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};
use url::Url;

const LIMIT: usize = 1024;
const TIMEOUT: Duration = Duration::from_secs(20);
pub const MIGRATE:&str="
alter table sites add column pos integer;
alter table sites add column leaf text;
alter table defs add column utf16 integer;
alter table defs add column leaf text;
create index def_leaf on defs(leaf);
create index def_location on defs(path,line,utf16);
create table semantic(owner integer references defs on delete cascade,target text,dest integer references defs on delete cascade,line integer,primary key(owner,target)) without rowid;
create index incoming_semantic on semantic(dest,owner);
create table enrichment(id integer primary key,revision integer,server text,state text,attempted integer,updated integer);
insert into enrichment values(1,0,'','pending',0,0);
update files set stamp='',digest='';
pragma user_version=5;";

pub fn enabled() -> bool {
    !matches!(env::var("TUCK_LSP").as_deref(), Ok("off" | "0" | "false"))
}

pub fn attach(db: &Connection) -> Result<()> {
    let union = if enabled() {
        " union all select owner,'call',dest,line from semantic"
    } else {
        ""
    };
    db.execute_batch(&format!(
        "create temp view active_links as select * from linked{union}"
    ))?;
    Ok(())
}

pub fn utf16(source: &str, end: usize, byte_column: usize) -> Option<usize> {
    // Do not rescan arbitrarily long minified lines for every identifier.
    if byte_column > 8192 {
        return None;
    }
    let prefix = source.get(end.checked_sub(byte_column)?..end)?;
    Some(prefix.encode_utf16().count())
}

#[derive(Clone)]
enum Server {
    Native(PathBuf),
    Node {
        node: PathBuf,
        cli: PathBuf,
        ts: PathBuf,
    },
}
fn trusted(path: &Path, root: &Path) -> Option<PathBuf> {
    let file = path.canonicalize().ok()?;
    (file.is_file() && !file.starts_with(root)).then_some(file)
}

fn native(dir: &Path, root: &Path) -> Option<Server> {
    let executable = if cfg!(windows) { "tsgo.exe" } else { "tsgo" };
    let wrapper = dir.join(if cfg!(windows) {
        "node_modules/@typescript/native-preview/bin/tsgo"
    } else {
        "tsgo"
    });
    if let Some(file) = trusted(&wrapper, root) {
        if file.ends_with("@typescript/native-preview/bin/tsgo") {
            let platform = match env::consts::OS {
                "macos" => "darwin",
                "windows" => "win32",
                os => os,
            };
            let arch = match env::consts::ARCH {
                "x86_64" => "x64",
                "aarch64" => "arm64",
                a => a,
            };
            let base = file.parent()?.parent()?.parent()?;
            return trusted(
                &base.join(format!("native-preview-{platform}-{arch}/lib/{executable}")),
                root,
            )
            .map(Server::Native);
        }
    }
    trusted(&dir.join(executable), root).map(Server::Native)
}

impl Server {
    fn find(root: &Path) -> Option<Self> {
        // One canonical project root per CLI or stdio server.
        static SERVER: std::sync::OnceLock<Option<Server>> = std::sync::OnceLock::new();
        SERVER.get_or_init(|| Self::discover(root)).clone()
    }
    fn discover(root: &Path) -> Option<Self> {
        let path = env::var_os("PATH")?;
        let dirs =
            || env::split_paths(&path).filter(|dir| dir.is_absolute() && !dir.starts_with(root));
        if let Some(file) = env::var_os("TUCK_TSGO") {
            let file = PathBuf::from(file);
            if !file.is_absolute() {
                return None;
            }
            return trusted(&file, root).map(Self::Native);
        }
        if env::var_os("TUCK_TS_LSP").is_none() {
            if let Some(native) = dirs().find_map(|dir| native(&dir, root)) {
                return Some(native);
            }
        }
        let node = dirs().find_map(|dir| {
            trusted(
                &dir.join(if cfg!(windows) { "node.exe" } else { "node" }),
                root,
            )
        })?;
        // Never evaluate a shell wrapper or let a repository select a program.
        let cli = if let Some(file) = env::var_os("TUCK_TS_LSP") {
            let file = PathBuf::from(file);
            if !file.is_absolute() {
                return None;
            }
            trusted(&file, root)?
        } else {
            dirs().find_map(|dir| {
                let launcher = dir.join(if cfg!(windows) {
                    "node_modules/typescript-language-server/lib/cli.mjs"
                } else {
                    "typescript-language-server"
                });
                trusted(&launcher, root)
                    .filter(|p| p.ends_with("typescript-language-server/lib/cli.mjs"))
            })?
        };
        let modules = cli.parent()?.parent()?.parent()?;
        let ts = trusted(&modules.join("typescript/lib/tsserver.js"), root)?;
        Some(Self::Node { node, cli, ts })
    }
    fn key(&self) -> Result<String> {
        let mut key = blake3::Hasher::new();
        let files = match self {
            Self::Native(path) => vec![path],
            Self::Node { node, cli, ts } => vec![node, cli, ts],
        };
        for p in files {
            key.update(p.as_os_str().as_encoded_bytes());
            key.update(format!("{:?}", p.metadata()?.modified()?).as_bytes());
        }
        Ok(key.finalize().to_string())
    }
}

struct Rpc<R, W> {
    read: R,
    write: W,
    seq: u32,
}
impl<R: BufRead, W: Write> Rpc<R, W> {
    fn send(&mut self, msg: Value) -> Result<()> {
        let body = serde_json::to_vec(&msg)?;
        write!(self.write, "Content-Length: {}\r\n\r\n", body.len())?;
        self.write.write_all(&body)?;
        self.write.flush()?;
        Ok(())
    }
    fn read(&mut self) -> Result<Value> {
        let mut length = None;
        for _ in 0..32 {
            let mut header = String::new();
            let bytes = self.read.by_ref().take(4096).read_line(&mut header)?;
            ensure!((1..4096).contains(&bytes), "LSP header");
            if header.trim().is_empty() {
                let n: usize = length.context("Missing content length")?;
                ensure!(n <= 2 * 1024 * 1024, "Oversized LSP message");
                let mut body = vec![0; n];
                self.read.read_exact(&mut body)?;
                return Ok(serde_json::from_slice(&body)?);
            }
            if let Some((key, value)) = header.split_once(':') {
                if key.eq_ignore_ascii_case("Content-Length") {
                    length = Some(value.trim().parse()?)
                }
            }
        }
        bail!("Invalid headers")
    }
    fn notify(&mut self, method: &str, params: Value) -> Result<()> {
        self.send(json!({"jsonrpc":"2.0","method":method,"params":params}))
    }
    fn request(&mut self, method: &str, params: Value) -> Result<Value> {
        self.seq += 1;
        let mut message = json!({"jsonrpc":"2.0","id":self.seq,"method":method});
        if !params.is_null() {
            message["params"] = params
        }
        self.send(message)?;
        loop {
            let mut msg = self.read()?;
            if msg.get("method").is_some() {
                if let Some(id) = msg.get("id") {
                    self.send(json!({"jsonrpc":"2.0","id":id,"error":{"code":-32601,"message":"Unsupported client request"}}))?;
                }
            } else if msg["id"] == self.seq {
                ensure!(msg.get("error").is_none(), "LSP request failed: {method}");
                return Ok(msg["result"].take());
            }
        }
    }
}

struct Site {
    path: String,
    digest: String,
    owner: i64,
    key: String,
    line: usize,
    pos: usize,
}
struct Hit {
    site: Site,
    location: Option<(String, u64, u64)>,
}
fn location(v: &Value, root: &Path) -> Option<(String, u64, u64)> {
    let loc = match v.as_array().map(Vec::as_slice) {
        Some([one]) => one,
        Some(_) => return None,
        None => v,
    };
    let uri = Url::parse(loc.get("uri").or_else(|| loc.get("targetUri"))?.as_str()?).ok()?;
    if uri.scheme() != "file" || uri.host_str().is_some() {
        return None;
    }
    let path = uri.to_file_path().ok()?;
    #[cfg(windows)]
    let path = path.canonicalize().ok()?;
    let rel = path.strip_prefix(root).ok()?.to_str()?;
    let start = &loc
        .get("targetSelectionRange")
        .or_else(|| loc.get("range"))?["start"];
    Some((
        rel.into(),
        start["line"].as_u64()?.checked_add(1)?,
        start["character"].as_u64()?,
    ))
}

fn batch<R: BufRead, W: Write>(
    mut rpc: Rpc<R, W>,
    root: PathBuf,
    ts: Option<PathBuf>,
    sites: Vec<Site>,
) -> Result<Vec<Hit>> {
    let uri = Url::from_directory_path(&root)
        .ok()
        .context("Project URI")?;
    let options=ts.map(|ts|json!({"disableAutomaticTypingAcquisition":true,"maxTsServerMemory":192,"tsserver":{"path":ts,"useSyntaxServer":"never"}})).unwrap_or_else(||json!({}));
    let ready = rpc.request(
        "initialize",
        json!({
            "processId":std::process::id(),"rootUri":uri.as_str(),
            "capabilities":{"general":{"positionEncodings":["utf-16"]}},
            "initializationOptions":options
        }),
    )?;
    ensure!(
        ready["capabilities"]["positionEncoding"]
            .as_str()
            .unwrap_or("utf-16")
            == "utf-16",
        "Unsupported positions"
    );
    rpc.notify("initialized", json!({}))?;
    let mut opened = String::new();
    let mut current = String::new();
    let mut hits = vec![];
    for site in sites {
        if current != site.path {
            if !opened.is_empty() {
                rpc.notify(
                    "textDocument/didClose",
                    json!({"textDocument":{"uri":opened}}),
                )?;
            }
            let file = root.join(&site.path);
            ensure!(
                file.canonicalize()? == file && file.metadata()?.len() <= 1048576,
                "Changed path"
            );
            let source = fs::read_to_string(&file)?;
            ensure!(
                blake3::hash(source.as_bytes()).to_string() == site.digest,
                "Changed file"
            );
            let lang = match file.extension().and_then(|s| s.to_str()) {
                Some("tsx") => "typescriptreact",
                Some("jsx") => "javascriptreact",
                Some("js" | "mjs" | "cjs") => "javascript",
                _ => "typescript",
            };
            opened = Url::from_file_path(file)
                .ok()
                .context("Document URI")?
                .to_string();
            rpc.notify(
                "textDocument/didOpen",
                json!({"textDocument":{"uri":opened,"languageId":lang,"version":1,"text":source}}),
            )?;
            current.clone_from(&site.path);
        }
        let v=rpc.request("textDocument/definition",json!({"textDocument":{"uri":opened},"position":{"line":site.line-1,"character":site.pos}}))?;
        // Negative answers are also cached until an input changes.
        hits.push(Hit {
            site,
            location: location(&v, &root),
        });
    }
    rpc.request("shutdown", Value::Null)?;
    rpc.send(json!({"jsonrpc":"2.0","method":"exit"}))?;
    Ok(hits)
}

fn launch(server: Server, root: &Path, sites: Vec<Site>) -> Result<Vec<Hit>> {
    let (mut cmd, ts) = match server {
        Server::Native(path) => {
            let mut c = Command::new(path);
            c.arg("--lsp")
                .env("GOMEMLIMIT", "96MiB")
                .env("GOMAXPROCS", "2");
            (c, None)
        }
        Server::Node { node, cli, ts } => {
            let mut c = Command::new(node);
            c.arg(cli);
            (c, Some(ts))
        }
    };
    cmd.arg("--stdio")
        .current_dir(root)
        .env_remove("NODE_OPTIONS")
        .env_remove("NODE_PATH")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000);
    }
    let mut child = cmd.spawn()?;
    let rpc = Rpc {
        read: BufReader::new(child.stdout.take().unwrap()),
        write: child.stdin.take().unwrap(),
        seq: 0,
    };
    let project = root.to_owned();
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        let _ = tx.send(batch(rpc, project, ts, sites));
    });
    let result = rx.recv_timeout(TIMEOUT);
    let start = Instant::now();
    while result.is_ok()
        && child.try_wait()?.is_none()
        && start.elapsed() < Duration::from_millis(500)
    {
        thread::sleep(Duration::from_millis(10));
    }
    if child.try_wait()?.is_none() {
        let _ = child.kill();
    }
    child.wait()?;
    result.context("LSP timeout")?
}

fn plan(db: &Connection, key: &str) -> Result<(i64, bool, bool)> {
    db.query_row(
        "select revision,server<>?1,server=?1 and
            (state='ready' or (state='failed' and unixepoch()-updated<120))
         from enrichment",
        [key],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
    )
    .map_err(Into::into)
}

fn enrich(
    db: &mut Connection,
    root: &Path,
    server: Server,
    path: &str,
    symbol: &str,
    mode: &str,
    depth: u64,
) -> Result<()> {
    let key = server.key()?;
    let (revision, reset, done) = plan(db, &key)?;
    if done {
        return Ok(());
    }
    // Invalid or ambiguous queries must not trigger a project analysis.
    let Ok(id) = crate::query::symbol_id(db, path, symbol) else {
        return Ok(());
    };
    let leaf: Option<String> = db
        .query_row("select leaf from defs where id=?", [id], |r| r.get(0))
        .optional()?
        .flatten();
    let Some(leaf) = leaf else { return Ok(()) };
    if depth == 1 && !matches!(mode, "callers" | "impact") {
        let need: bool = db.query_row(
            "select exists(select 1 from sites s where s.owner=? and (s.checked=0 or ?)
             and s.kind='call' and s.pos is not null
             and (select count(*) from bindings b where b.key=s.target)<>1
             and exists(select 1 from defs t where t.leaf=s.leaf))",
            params![id, reset],
            |r| r.get(0),
        )?;
        if !need {
            return Ok(());
        }
    }
    let lock = fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(Path::new(db.path().context("Database")?).with_extension("lsp-lock"))?;
    let start = Instant::now();
    loop {
        match lock.try_lock() {
            Ok(()) => break,
            Err(fs::TryLockError::WouldBlock) if start.elapsed() < TIMEOUT => {
                thread::sleep(Duration::from_millis(40))
            }
            Err(_) => return Ok(()),
        }
    }
    // Recheck after taking the per-project lock. Never hold a DB write lock
    // while TypeScript is running.
    let (current, reset, done) = plan(db, &key)?;
    if revision != current || done {
        return Ok(());
    }
    let mut sites = {
        let mut statement = db.prepare(
            "select d.path,f.digest,s.owner,s.target,s.line,s.pos
        from sites s join defs d on d.id=s.owner join files f on f.path=d.path
        where s.kind='call' and s.pos is not null and (s.checked=0 or ?4)
        and (select count(*) from bindings b where b.key=s.target)<>1
        and exists(select 1 from defs t where t.leaf=s.leaf)
        order by (d.path=?1) desc,(s.leaf=?2) desc,d.path,s.line,s.pos limit ?3",
        )?;
        let rows = statement.query_map(params![path, leaf, LIMIT + 1, reset], |r| {
            Ok(Site {
                path: r.get(0)?,
                digest: r.get(1)?,
                owner: r.get(2)?,
                key: r.get(3)?,
                line: r.get(4)?,
                pos: r.get(5)?,
            })
        })?;
        rows.collect::<rusqlite::Result<Vec<_>>>()?
    };
    let limited = sites.len() > LIMIT;
    sites.truncate(LIMIT);
    let count = sites.len();
    let result = if count == 0 {
        Ok(vec![])
    } else {
        launch(server, root, sites)
    };
    if count > 0 {
        crate::index::sync(db, root)?;
    }
    let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    if tx.query_row("select revision from enrichment", [], |r| {
        r.get::<_, i64>(0)
    })? != revision
    {
        return Ok(());
    }
    if reset {
        crate::invalidation::clear(&tx)?;
    }
    let state = if result.is_err() {
        "failed"
    } else if limited {
        "limited"
    } else {
        "ready"
    };
    if let Ok(hits) = &result {
        let mut lookup = tx.prepare(
            "select min(id) from defs where path=? and line=? and utf16=? having count(*)=1",
        )?;
        let mut save = tx.prepare("insert or ignore into semantic values(?,?,?,?)")?;
        let mut mark =
            tx.prepare("update sites set checked=1 where owner=? and kind='call' and target=?")?;
        for h in hits {
            mark.execute(params![h.site.owner, h.site.key])?;
            let Some((path, line, pos)) = &h.location else {
                continue;
            };
            if let Some(dest) = lookup
                .query_row(params![path, line, pos], |r| r.get::<_, i64>(0))
                .optional()?
            {
                save.execute(params![h.site.owner, h.site.key, dest, h.site.line])?;
            }
        }
    }
    tx.execute(
        "update enrichment set state=?,server=?,attempted=?,updated=unixepoch()",
        params![state, key, count],
    )?;
    tx.commit()?;
    result.map(|_| ())
}

pub fn auto(db: &mut Connection, root: &Path, path: &str, symbol: &str, mode: &str, depth: u64) {
    if !enabled()
        || !Path::new(path)
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|ext| crate::index::MODULE_EXTS.contains(&ext))
    {
        return;
    }
    if let Some(server) = Server::find(root) {
        if let Err(error) = enrich(db, root, server, path, symbol, mode, depth) {
            eprintln!("Tuck LSP: {error}. Using static graph.");
        }
    }
}

pub fn status(db: &Connection, root: &Path) -> Result<String> {
    if !enabled() {
        return Ok("off".into());
    }
    let (mut state, batch, hits, checked): (String, usize, usize, usize) = db.query_row(
        "select state,attempted,(select count(*) from semantic),
         (select count(*) from sites where checked=1) from enrichment",
        [],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
    )?;
    if Server::find(root).is_none() {
        state = if hits == 0 { "unavailable" } else { "cached" }.into()
    }
    Ok(format!("{state} resolved={hits}/{checked} batch={batch}"))
}
