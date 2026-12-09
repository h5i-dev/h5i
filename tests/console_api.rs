//! End-to-end tests for the app console (`h5i ui`).
#![cfg(feature = "web")]

use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};

use tempfile::TempDir;

const H5I: &str = env!("CARGO_BIN_EXE_h5i");

// ─── a repository ───────────────────────────────────────────────────────────

struct Repo {
    dir: PathBuf,
    _root: TempDir,
}

impl Repo {
    fn new() -> Repo {
        let root = TempDir::new().expect("tempdir");
        let dir = root.path().join("repo");
        ok(Command::new("git").args(["init", "-b", "main"]).arg(&dir));
        git(&dir, &["config", "user.name", "Console Tester"]);
        git(&dir, &["config", "user.email", "console@h5i.test"]);
        std::fs::write(dir.join("README.md"), "seed\n").unwrap();
        git(&dir, &["add", "."]);
        git(&dir, &["commit", "-m", "seed"]);
        Repo { dir, _root: root }
    }
}

fn git(dir: &Path, args: &[&str]) {
    ok(Command::new("git").args(args).current_dir(dir));
}

fn ok(cmd: &mut Command) {
    let out = cmd.output().expect("spawn");
    assert!(
        out.status.success(),
        "{:?} failed: {}",
        cmd,
        String::from_utf8_lossy(&out.stderr)
    );
}

// ─── the console under test ──────────────────────────────────────────────────

struct Console {
    child: Child,
    /// `127.0.0.1:<port>`: also the `Host` header and the self-origin.
    addr: String,
    token: String,
}

impl Console {
    /// Start `h5i ui` on an OS-assigned port and wait for its URL line.
    ///
    /// Reading that line is a sufficient handshake, by construction: the
    /// command binds the listener *before* it prints (that is why
    /// `Console::bind` and `Console::serve` are separate), so by the time the
    /// URL exists the socket is listening and a connection can only queue in
    /// the accept backlog. Never be refused.
    fn start(repo: &Repo) -> Console {
        let mut child = Command::new(H5I)
            .args(["ui", "--port", "0"])
            .current_dir(&repo.dir)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("spawn h5i ui");

        let stdout = child.stdout.take().expect("piped stdout");
        let mut lines = BufReader::new(stdout).lines();
        let url = loop {
            match lines.next() {
                Some(Ok(line)) if line.contains("http://127.0.0.1:") => break line,
                Some(Ok(_)) => continue,
                // The process died before printing a URL. Kill-and-report
                // rather than block forever on a pipe that will never fill.
                _ => {
                    let _ = child.kill();
                    let mut err = String::new();
                    if let Some(mut e) = child.stderr.take() {
                        let _ = e.read_to_string(&mut err);
                    }
                    panic!("h5i ui exited before printing a URL; stderr:\n{err}");
                }
            }
        };

        let url = url.trim();
        let start = url.find("http://").expect("a url on the line");
        let url = &url[start..];
        let rest = url.strip_prefix("http://").unwrap();
        let (addr, query) = rest.split_once("/?").expect("host and query");
        let token = query
            .strip_prefix("token=")
            .expect("a token in the query")
            .to_string();
        assert_eq!(token.len(), 32, "128 bits of hex: {token}");

        // Keep draining stdout for the life of the console. Dropping the read
        // end here would close the pipe, and the next line the command prints
        // (it prints two more after the URL) would kill it, which surfaces as
        // a connection reset three assertions later, only when the machine is
        // busy enough for the ordering to flip. Detached: the reader ends when
        // `Drop` kills the child and the pipe closes.
        std::thread::spawn(move || lines.for_each(drop));

        Console {
            child,
            addr: addr.to_string(),
            token,
        }
    }

    fn get(&self, path: &str) -> Reply {
        self.request("GET", path, &[])
    }

    fn get_with(&self, path: &str, headers: &[(&str, &str)]) -> Reply {
        self.request("GET", path, headers)
    }

    /// With the token in the query string, the way the printed URL carries it.
    fn get_authed(&self, path: &str) -> Reply {
        let sep = if path.contains('?') { '&' } else { '?' };
        self.request("GET", &format!("{path}{sep}token={}", self.token), &[])
    }

    /// With the cookie the page holds after its first load.
    fn get_with_cookie(&self, path: &str) -> Reply {
        self.request(
            "GET",
            path,
            &[("Cookie", &format!("h5i_console={}", self.token))],
        )
    }

    fn request(&self, method: &str, path: &str, headers: &[(&str, &str)]) -> Reply {
        let mut sock = TcpStream::connect(&self.addr).expect("connect to the console");
        let mut head = format!(
            "{method} {path} HTTP/1.1\r\nHost: {}\r\nConnection: close\r\n",
            self.addr
        );
        for (k, v) in headers {
            head.push_str(&format!("{k}: {v}\r\n"));
        }
        head.push_str("\r\n");
        sock.write_all(head.as_bytes()).expect("write request");
        // `Connection: close` makes the server hang up after the response, so
        // read-to-end terminates without parsing Content-Length.
        let mut raw = Vec::new();
        sock.read_to_end(&mut raw).expect("read response");
        Reply::parse(&raw)
    }

    fn origin(&self) -> String {
        format!("http://{}", self.addr)
    }
}

impl Drop for Console {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

struct Reply {
    status: u16,
    headers: String,
    body: Vec<u8>,
}

impl Reply {
    fn parse(raw: &[u8]) -> Reply {
        let split = raw
            .windows(4)
            .position(|w| w == b"\r\n\r\n")
            .expect("a header/body boundary");
        let head = String::from_utf8_lossy(&raw[..split]).into_owned();
        let status = head
            .lines()
            .next()
            .and_then(|l| l.split_whitespace().nth(1))
            .and_then(|c| c.parse().ok())
            .expect("a status code");
        Reply {
            status,
            headers: head.to_lowercase(),
            body: raw[split + 4..].to_vec(),
        }
    }

    fn text(&self) -> String {
        String::from_utf8_lossy(&self.body).into_owned()
    }
}

// ─── the gate ────────────────────────────────────────────────────────────────

#[test]
fn the_console_is_reachable_only_with_the_token_it_printed() {
    let repo = Repo::new();
    let ui = Console::start(&repo);

    assert_eq!(ui.get("/api/apps").status, 401, "no token at all");
    assert_eq!(
        ui.get("/api/apps?token=deadbeefdeadbeefdeadbeefdeadbeef")
            .status,
        401,
        "a wrong token of the right length"
    );
    assert_eq!(
        ui.get_with("/api/apps", &[("Cookie", "h5i_console=nope")])
            .status,
        401,
        "a wrong cookie"
    );
    // Another loopback service's cookie is not this console's.
    assert_eq!(
        ui.get_with(
            "/api/apps",
            &[("Cookie", &format!("jupyter={}", ui.token))]
        )
        .status,
        401,
        "the right value under the wrong cookie name"
    );

    assert_eq!(ui.get_authed("/api/apps").status, 200);
    assert_eq!(ui.get_with_cookie("/api/apps").status, 200);
}

#[test]
fn a_page_on_another_origin_cannot_read_the_console_even_holding_the_token() {
    let repo = Repo::new();
    let ui = Console::start(&repo);

    let refused = ui.get_with(
        &format!("/api/apps?token={}", ui.token),
        &[("Origin", "http://evil.test")],
    );
    assert_eq!(refused.status, 403, "{}", refused.text());

    // The page's own fetches send Origin too, and must still get through.
    let same = ui.get_with(
        "/api/apps",
        &[
            ("Origin", &ui.origin()),
            ("Cookie", &format!("h5i_console={}", ui.token)),
        ],
    );
    assert_eq!(same.status, 200, "{}", same.text());
}

#[test]
fn loading_the_page_hands_over_the_cookie_the_rest_of_the_session_uses() {
    let repo = Repo::new();
    let ui = Console::start(&repo);

    let page = ui.get_authed("/");
    assert_eq!(page.status, 200);
    assert!(
        page.headers.contains(&format!(
            "set-cookie: h5i_console={}; path=/; httponly; samesite=strict",
            ui.token
        )),
        "the page must set a strict, script-invisible cookie; got:\n{}",
        page.headers
    );
}

#[test]
fn the_console_has_no_way_to_change_anything() {
    let repo = Repo::new();
    let ui = Console::start(&repo);

    // Read-only is the console's central claim, and it is only true as long as
    // no route answers a mutating method. 405 means the router knows the path
    // and refuses the verb, which is the assertion, not 404.
    for method in ["POST", "PUT", "PATCH", "DELETE"] {
        let reply = ui.request(
            method,
            &format!("/api/apps?token={}", ui.token),
            &[("Content-Length", "0")],
        );
        assert_eq!(
            reply.status, 405,
            "{method} /api/apps should be method-not-allowed, got {}",
            reply.status
        );
    }
}

// ─── the payloads ────────────────────────────────────────────────────────────

#[test]
fn apps_expose_scoped_sources_and_indirect_history_without_executing_code() {
    let repo = Repo::new();
    std::fs::write(repo.dir.join("h5i-app.toml"), "[check]\ntheorems = [\"Booking.safe\"]\n").unwrap();
    std::fs::write(repo.dir.join("Spec.lean"), "def Reachable := True\n").unwrap();
    let model = serde_json::json!({"version":1,"title":"Booking","description":"Reservations","author":"test agent",
      "nodes":[
        {"id":"safe","kind":"guarantee","title":"No overlap","description":""},
        {"id":"reach","kind":"assumption","title":"Reachability","description":"","sources":[{"path":"Spec.lean","anchor":"def Reachable"}]}
      ],"edges":[{"from":"safe","to":"reach","kind":"assumes"}]});
    std::fs::write(repo.dir.join("h5i-app.ui.json"), serde_json::to_vec(&model).unwrap()).unwrap();
    git(&repo.dir, &["add", "."]);
    git(&repo.dir, &["commit", "-m", "original guarantee"]);
    std::fs::write(repo.dir.join("Spec.lean"), "def Reachable := False\n").unwrap();
    git(&repo.dir, &["add", "."]);
    git(&repo.dir, &["commit", "-m", "changed dependency"]);
    std::fs::write(repo.dir.join("Spec.lean"), "def Reachable := 1 = 2\n").unwrap();
    std::fs::write(repo.dir.join("secret.txt"), "must not be served").unwrap();
    let console = Console::start(&repo);
    assert_eq!(console.get("/api/apps").status, 401);
    let apps = console.get_authed("/api/apps");
    assert_eq!(apps.status, 200);
    let apps: serde_json::Value = serde_json::from_slice(&apps.body).unwrap();
    assert_eq!(apps[0]["title"], "Booking");
    let detail = console.get_authed("/api/apps/detail?project=.");
    assert_eq!(detail.status, 200);
    let detail: serde_json::Value = serde_json::from_slice(&detail.body).unwrap();
    assert_eq!(detail["required_theorems"][0], "Booking.safe");
    assert_eq!(detail["runs"].as_array().unwrap().len(), 0);
    let source = console.get_authed("/api/apps/source?project=.&path=Spec.lean&anchor=Reachable");
    assert_eq!(source.status, 200);
    assert_eq!(console.get_authed("/api/apps/source?project=.&path=secret.txt").status, 400);
    assert_eq!(console.get_authed("/api/apps/source?project=..&path=Spec.lean").status, 400);
    let history = console.get_authed("/api/apps/changes?project=.&baseline=HEAD");
    assert_eq!(history.status, 200);
    let history: serde_json::Value = serde_json::from_slice(&history.body).unwrap();
    assert_eq!(history["comparison"][0]["affected"][0], "No overlap");
    assert!(history["comparison"][0]["before"].as_str().unwrap().contains("False"));
    assert!(history["revisions"].as_array().unwrap().iter().any(|r| r["message"] == "changed dependency"));
    assert_eq!(std::fs::read_to_string(repo.dir.join("Spec.lean")).unwrap(), "def Reachable := 1 = 2\n");
    assert!(!repo.dir.join(".h5i/app/runs").exists());
}

// ─── the bundle ──────────────────────────────────────────────────────────────

#[test]
fn the_binary_carries_a_real_console_and_not_the_build_scripts_stub() {
    let repo = Repo::new();
    let ui = Console::start(&repo);

    let page = ui.get_authed("/");
    assert_eq!(page.status, 200);
    let html = page.text();

    // The stub `build.rs` writes when H5I_SKIP_WEB_BUILD is set says so in as
    // many words. A binary serving it would look completely healthy (200, a
    // page, no error anywhere) which is exactly why it is asserted against.
    assert!(
        !html.contains("console bundle not built"),
        "this binary embeds the build-script stub, not the console. Build the \
         frontend (`cd web && npm ci && npm run build`) and rebuild without \
         H5I_SKIP_WEB_BUILD.\n{html}"
    );

    // The page references more than its script (the tab icon too), so each
    // asset is checked by kind rather than by order.
    let assets: Vec<String> = html
        .split("/assets/")
        .skip(1)
        .map(|rest| rest.split(['"', '\'']).next().unwrap_or("").to_string())
        .collect();
    let asset = assets
        .iter()
        .find(|a| a.ends_with(".js"))
        .unwrap_or_else(|| panic!("the page should reference a bundled script, got {assets:?}"))
        .clone();

    let served = ui.get_authed(&format!("/assets/{asset}"));
    assert_eq!(served.status, 200, "the referenced asset must be embedded");
    assert!(
        served.headers.contains("content-type: text/javascript"),
        "assets need their real media type or the browser refuses the module:\n{}",
        served.headers
    );
    assert!(!served.body.is_empty());

    if let Some(icon) = assets.iter().find(|a| a.ends_with(".png")) {
        let served = ui.get_authed(&format!("/assets/{icon}"));
        assert_eq!(served.status, 200, "the tab icon must be embedded");
        assert!(
            served.headers.contains("content-type: image/png"),
            "the tab icon needs its media type:\n{}",
            served.headers
        );
    }

    assert_eq!(
        ui.get_authed("/assets/does-not-exist.js").status,
        404,
        "a missing asset is a 404, not a panic"
    );
}
