//! `h5i app lint`: source checks for the shapes the proofs assume but cannot
//! see.
//!
//! - Every mutating route of a server crate takes an `Actor` (an
//!   authenticated caller). Opt out with `h5i-allow: no-actor` on or above the
//!   route.
//! - The kernel's `Command` carries no client-set identity or privilege field:
//!   identity comes from the `Actor`. Opt out with `h5i-allow: privileged-field`.
//! - A `TransactionalKernel` impl that declares read-only commands (`fn read_only`) comes
//!   with a proof of `H5iAppLib.ReadOnly.Sound`: the engine skips locks and
//!   retries for them on the strength of it.
//! - An `[authz]` app's kernel invokes `h5i_app_std::authz_kernel!` once, no
//!   crate of it hand-writes an `impl TransactionalKernel`, `Store` or `AuthzKernel`, and
//!   its `h5i_app_*` dependencies are the framework's packages (`deps`).
//!   Hygiene for the first two (macro output is not seen); the third reads
//!   Cargo's resolution.
//! - A report, never a failure: whether the proofs state a universal
//!   authorization theorem, or the framework proves one.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use anyhow::{Result, bail};

use crate::manifest::Project;
use crate::rust;
use crate::util::Out;

pub fn lint(p: &Project, out: &Out) -> Result<()> {
    let mut bad = route_coverage(p);
    bad.extend(command_hygiene(p));
    let (ro_bad, ro_notes) = read_only_proof_notes(p);
    bad.extend(ro_bad);
    for n in ro_notes {
        out.note(&n);
    }
    bad.extend(guarded_wiring(p));
    let (actor_bad, actor_notes) = actor_paths(p);
    bad.extend(actor_bad);
    for n in actor_notes {
        out.note(&n);
    }
    if let Some(note) = authz_coverage(p) {
        out.note(&note);
    }
    // `tenant-of-token` opted in: report whether the server is linked to the
    // principal function it is proven for. A report, never a failure.
    if p.principal_fn().is_some() {
        let l = crate::tenant::linkage(p);
        out.note(&match l.why_not() {
            None => "tenant: linked (source check): every `HmacAuth::new` is given the kernel's principal function".to_string(),
            Some(why) => format!("tenant: not linked, the tenant stays reviewed: {why}"),
        });
    }
    if !bad.is_empty() {
        bail!("{}: lint failed:\n  {}", p.display(), bad.join("\n  "));
    }
    Ok(())
}

fn rs_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for e in entries.flatten() {
        let p = e.path();
        if p.is_dir() {
            let n = e.file_name();
            if !matches!(n.to_string_lossy().as_ref(), "target" | ".lake" | ".git" | "proofs") {
                rs_files(&p, out);
            }
        } else if p.extension().is_some_and(|x| x == "rs") {
            out.push(p);
        }
    }
}

/// The crate a file belongs to: its nearest ancestor with a Cargo.toml.
fn crate_of(f: &Path) -> Option<PathBuf> {
    f.ancestors().skip(1).find(|d| d.join("Cargo.toml").is_file()).map(Path::to_path_buf)
}

/// A crate that runs a kernel: one depending on axum, h5i-app-http, the h1
/// server itself (h5i-app-server), or the device engines (h5i-app-device:
/// firmware, with or without HTTP).
pub(crate) fn is_server(krate: &Path) -> bool {
    let text = std::fs::read_to_string(krate.join("Cargo.toml")).unwrap_or_default();
    text.lines().any(|l| {
        let l = l.trim_start();
        l.starts_with("axum")
            || l.starts_with("h5i-app-http")
            || l.starts_with("h5i-app-server")
            || l.starts_with("h5i-app-device")
            || (l.starts_with("h5i-app ") && l.contains("http"))
    })
}

fn rel(p: &Project, f: &Path) -> String {
    f.strip_prefix(&p.root).unwrap_or(f).display().to_string()
}

/// Read `text` from `start` (just past a `(`) and return the substring up to the
/// matching close paren.
fn balanced_parens(text: &str, start: usize) -> &str {
    let bytes = text.as_bytes();
    let mut depth = 1i32;
    let mut i = start;
    while i < bytes.len() {
        match bytes[i] {
            b'(' => depth += 1,
            b')' => {
                depth -= 1;
                if depth == 0 {
                    return &text[start..i];
                }
            }
            _ => {}
        }
        i += 1;
    }
    &text[start..]
}

/// Substring from just inside a `{` up to its matching `}`.
fn balanced_braces(text: &str) -> &str {
    let bytes = text.as_bytes();
    let mut depth = 1i32;
    for (i, b) in bytes.iter().enumerate() {
        match b {
            b'{' => depth += 1,
            b'}' => {
                depth -= 1;
                if depth == 0 {
                    return &text[..i];
                }
            }
            _ => {}
        }
    }
    text
}

/// Every mutating route's handler takes an `Actor<`.
fn route_coverage(p: &Project) -> Vec<String> {
    let mut all = Vec::new();
    rs_files(&p.root, &mut all);
    let files: Vec<(PathBuf, PathBuf)> =
        all.into_iter().filter_map(|f| crate_of(&f).filter(|c| is_server(c)).map(|c| (f, c))).collect();
    // Which handler idents take an `Actor<`, per crate.
    let mut takes_actor = HashSet::new();
    let mut known = HashSet::new();
    for (f, ck) in &files {
        let text = std::fs::read_to_string(f).unwrap_or_default();
        let mut rest = text.as_str();
        while let Some(i) = rest.find("fn ") {
            let after = &rest[i + 3..];
            let name: String = after.chars().take_while(|c| c.is_alphanumeric() || *c == '_').collect();
            if let Some(paren) = after.find('(')
                && !name.is_empty()
            {
                known.insert((ck.clone(), name.clone()));
                if balanced_parens(after, paren + 1).contains("Actor<") {
                    takes_actor.insert((ck.clone(), name.clone()));
                }
            }
            // `name` is a prefix of `after` made of whole characters; with
            // no name, step over one character, however wide.
            let step = if name.is_empty() { after.chars().next().map_or(after.len(), char::len_utf8) } else { name.len() };
            rest = &after[step..];
        }
    }
    let mut bad = Vec::new();
    for (f, ck) in &files {
        let text = std::fs::read_to_string(f).unwrap_or_default();
        let lines: Vec<&str> = text.lines().collect();
        for (n, line) in lines.iter().enumerate() {
            let prev = n.checked_sub(1).map(|i| lines[i]).unwrap_or("");
            if line.contains("h5i-allow: no-actor") || prev.contains("h5i-allow: no-actor") {
                continue;
            }
            for m in ["post(", "put(", "delete(", "patch("] {
                let mut from = 0;
                while let Some(i) = line[from..].find(m) {
                    let at = from + i;
                    from = at + m.len();
                    let handler: String =
                        line[from..].chars().take_while(|c| c.is_alphanumeric() || *c == '_' || *c == ':').collect();
                    let ident = handler.rsplit("::").next().unwrap_or(&handler).to_string();
                    let key = (ck.clone(), ident.clone());
                    // Only judge handlers visible in this crate.
                    if !ident.is_empty() && known.contains(&key) && !takes_actor.contains(&key) {
                        bad.push(format!(
                            "{}:{}: {}({ident}) has no Actor<> parameter (or mark it `h5i-allow: no-actor`)",
                            rel(p, f),
                            n + 1,
                            m.trim_end_matches('(')
                        ));
                    }
                }
            }
        }
    }
    bad
}

/// Each `impl TransactionalKernel` the project's crates build (`crate::rust`: module trees,
/// `cfg(test)` left out, any spelling of the trait path), and any file that
/// does not parse.
fn kernel_impls(p: &Project) -> (Vec<rust::Impl>, Vec<String>) {
    let s = rust::Sources::under(&p.root);
    let impls = s.impls_of("TransactionalKernel");
    (impls, s.errors.into_iter().map(|e| rel_str(p, &e)).collect())
}

fn rel_str(p: &Project, s: &str) -> String {
    s.replace(&format!("{}/", p.root.display()), "")
}

/// Every `impl TransactionalKernel` that overrides `read_only` names its proof of
/// `H5iAppLib.Obligation.ReadOnlySound` as `[obligations] read-only`, which
/// `h5i app check` holds to exactly that statement. A hand-written proof that
/// only mentions `ReadOnly.Sound` is still accepted, with a note: its
/// statement is not checked. (An `[authz]` app writes no `impl TransactionalKernel`:
/// `Authz<T>` declares the view's read-only commands, and `h5i app check`
/// requires `<fn>.read_only_sound`.) A source that does not parse fails.
#[cfg(test)]
fn read_only_proof(p: &Project) -> Vec<String> {
    read_only_proof_notes(p).0
}

fn read_only_proof_notes(p: &Project) -> (Vec<String>, Vec<String>) {
    let named = p.manifest.obligations.read_only.is_some();
    let proven = named || crate::check::has_read_only_proof(p);
    let (impls, mut bad) = kernel_impls(p);
    let mut notes = Vec::new();
    for i in impls {
        // h5i-app-core's `Authz<T>`: its `read_only` is the view's, proven
        // for each app that runs it (`<fn>.read_only_sound`, required by
        // `h5i app check`), so it carries no proof of its own.
        let framework = i.self_ty == "Authz" && crate::util::package_name(&i.krate).as_deref() == Some("h5i-app-core");
        if !i.fns.contains("read_only") || framework {
            continue;
        }
        if !proven {
            bad.push(format!(
                "{}:{}: TransactionalKernel::read_only is overridden, but no proof in {} states `H5iAppLib.ReadOnly.Sound`; prove \
                 `H5iAppLib.Obligation.ReadOnlySound` and name the theorem as `[obligations] read-only`",
                rel(p, &i.file),
                i.line,
                p.proofs().display()
            ));
        } else if !named {
            notes.push(format!(
                "{}:{}: TransactionalKernel::read_only is overridden and a proof mentions `ReadOnly.Sound`, but its statement is not \
                 checked: name it as `[obligations] read-only` in {}",
                rel(p, &i.file),
                i.line,
                crate::manifest::FILE
            ));
        }
    }
    (bad, notes)
}

/// With `[authz] guarded`, the project writes no `TransactionalKernel`, `Store` or
/// `AuthzKernel` impl: the server runs `h5i_app_core::Authz<T>`, whose
/// `transition` is the guard (framework code), with the `AuthzKernel` impl
/// `h5i_app_std::authz_kernel!` writes and the `Store` `schema!` generates.
///
/// Hygiene, not a guarantee: the theorems hold for `Authz<T>` whatever the
/// rest of the server does, and this flags the plain way of running something
/// else instead. Code that only a macro or `include!` produces is not seen.
fn guarded_wiring(p: &Project) -> Vec<String> {
    let guarded = &p.manifest.authz.guarded;
    if guarded.is_empty() {
        return Vec::new();
    }
    let s = rust::Sources::under(&p.root);
    let mut bad = Vec::new();
    // The kernel's `App` and `guarded_transition` come from one
    // `authz_kernel!`, so the engine's guard instantiation is the proven one.
    if let Some(krate) = p.krate() {
        let k = rust::Sources::of_crate(&krate);
        let n = k.macro_calls(&["h5i_app_std", "authz_kernel"]);
        if n != 1 {
            bad.push(format!(
                "{}: the kernel invokes `h5i_app_std::authz_kernel!` (by that path) {n} times; with `[authz]` it must once, so \
                 that `App` runs the guard instantiation `guarded_transition` is proven for",
                rel(p, &krate)
            ));
        } else {
            // At the crate root: `extract` and the theorems are about the
            // root's `guarded_transition`, and only there does a hand-written
            // one collide with the macro's. From a module, `App` would run that
            // module's instantiation while a decoy at the root is proven.
            let lib = rust::lib_root(&krate);
            if rust::top_level_macro_calls(&lib, &["h5i_app_std", "authz_kernel"]) != 1 {
                bad.push(format!(
                    "{}: `h5i_app_std::authz_kernel!` must be invoked at the top level of the crate root (not in a \
                     module, not under `cfg`), so that the `guarded_transition` the theorems are about is the one \
                     it writes",
                    rel(p, &lib)
                ));
            }
        }
    }
    match crate::deps::framework_problems(p) {
        Ok(more) => bad.extend(more),
        Err(e) => bad.push(format!("reading the framework's packages: {e:#}")),
    }
    for (name, from) in [
        ("TransactionalKernel", "`h5i_app_core::Authz<T>` (run the kernel crate's `App`)"),
        ("Store", "`schema!`'s mapping macro (`<mapping>!(App, store <Name>)`)"),
        ("AuthzKernel", "`h5i_app_std::authz_kernel!` in the kernel crate"),
    ] {
        for i in s.impls_of(name) {
            bad.push(format!(
                "{}:{}: a hand-written `impl {name}`: with `[authz]` it comes from {from}, so that what the \
                 server runs is what the theorems are about",
                rel(p, &i.file),
                i.line
            ));
        }
    }
    bad
}

/// Under `[authz]`, the policy is judged for the principal the engine is
/// given, and only commands go through the guard. The handler-facing ways
/// around that fail: `.engine()` (whose `execute` takes any principal),
/// `.snapshot()` and `.snapshot_for()` (the tenant's state, unguarded); they
/// are for `main.rs`'s setup and for tests, and tests are not scanned. The
/// places that legitimately decide a principal or write outside commands
/// (`assume_authenticated`, `or_anonymous`, `.migrate()`) are listed as part
/// of the reviewed surface. Hygiene: what only a macro produces is not seen.
fn actor_paths(p: &Project) -> (Vec<String>, Vec<String>) {
    if p.manifest.authz.guarded.is_empty() {
        return (Vec::new(), Vec::new());
    }
    let s = rust::Sources::under(&p.root);
    let at = |f: &Path, l: usize| format!("{}:{l}", rel(p, f));
    let bad = s
        .calls_to(&["engine", "snapshot", "snapshot_for"])
        .into_iter()
        .map(|(f, l, n)| {
            format!(
                "{}: `{n}` outside tests: with `[authz]`, handlers act only through `H5iApp` with the request's \
                 `Actor`, since the policy is judged for whatever principal the engine is given and `snapshot` \
                 skips the guard (docs/design/design-app-authz.md, \"Who this is for\")",
                at(&f, l)
            )
        })
        .collect();
    let notes = s
        .calls_to(&["assume_authenticated", "or_anonymous", "migrate"])
        .into_iter()
        .map(|(f, l, n)| format!("[authz] reviewed surface: {}: `{n}` (decides a principal, or writes outside the guard)", at(&f, l)))
        .collect();
    (bad, notes)
}

/// The kernel's `Command` carries no client-set identity or privilege field.
fn command_hygiene(p: &Project) -> Vec<String> {
    let Some(krate) = p.krate() else { return Vec::new() };
    let mut files = Vec::new();
    rs_files(&krate.join("src"), &mut files);
    files.sort();
    let mut bad = Vec::new();
    for f in &files {
        let text = std::fs::read_to_string(f).unwrap_or_default();
        for (line, name) in flagged_command_fields(&text) {
            bad.push(format!(
                "{}:{line}: Command field `{name}` is client-settable identity or privilege (or mark it \
                 `h5i-allow: privileged-field`)",
                rel(p, f)
            ));
        }
    }
    bad
}

/// Denied identity/privilege fields in the `Command` type, as `(line, field)`.
pub fn flagged_command_fields(text: &str) -> Vec<(usize, String)> {
    const DENY: &[&str] = &["owner", "owner_id", "role", "is_admin", "admin", "tenant", "tenant_id", "principal"];
    let Some(start) = text.find("enum Command").or_else(|| text.find("struct Command")) else { return Vec::new() };
    let Some(brace) = text[start..].find('{') else { return Vec::new() };
    let body = balanced_braces(&text[start + brace + 1..]);
    let base_line = text[..start + brace].lines().count();
    let mut out = Vec::new();
    for (i, line) in body.lines().enumerate() {
        if line.contains("h5i-allow: privileged-field") {
            continue;
        }
        let code = line.split("//").next().unwrap_or("");
        for field in code.split(',') {
            let name = field.split(':').next().unwrap_or("").trim().trim_start_matches("pub ").trim();
            if DENY.contains(&name) {
                out.push((base_line + i, name.to_string()));
            }
        }
    }
    out
}

/// Whether the proofs of a kernel with commands state a universal
/// authorization theorem. `None` for a project that has no `Command`.
pub fn authz_coverage(p: &Project) -> Option<String> {
    let krate = p.krate()?;
    let guarded = &p.manifest.authz.guarded;
    if !guarded.is_empty() {
        let thms: Vec<String> = guarded.iter().map(|g| format!("{g}.authorized")).collect();
        let storage = match &p.manifest.authz.storage {
            Some(t) => format!("storage: {t}"),
            None => "storage: generated".to_string(),
        };
        return Some(format!(
            "authorization: framework-proven ({}; writes and disclosed rows, read-only noninterference; {storage})",
            thms.join(", ")
        ));
    }
    let mut files = Vec::new();
    rs_files(&krate.join("src"), &mut files);
    let has_commands = files.iter().any(|f| {
        let t = std::fs::read_to_string(f).unwrap_or_default();
        t.contains("enum Command") || t.contains("struct Command")
    });
    if !has_commands {
        return None;
    }
    let markers = ["WritesAuthorized", "theorem authorized", "writes_authorized", "writes_confined", "writes_scoped"];
    let (mut hit, mut schema, mut reads) = (false, false, false);
    if let Ok(entries) = std::fs::read_dir(p.proofs()) {
        for e in entries.flatten() {
            if e.path().extension().is_none_or(|x| x != "lean") {
                continue;
            }
            let t = std::fs::read_to_string(e.path()).unwrap_or_default();
            schema |= t.contains("WritesAuthorized");
            reads |= t.contains("ReadsAuthorized");
            hit |= markers.iter().any(|m| t.contains(m));
        }
    }
    Some(if hit {
        let tag = if schema { "schema" } else { "theorem" };
        format!("authorization: proven ({tag}{})", if reads { ", reads too" } else { "" })
    } else {
        "authorization: no universal authorization theorem (state one with H5iAppLib.Authz)".to_string()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn balanced_helpers() {
        assert_eq!(balanced_parens("f(a, g(b), c) x", 2), "a, g(b), c");
        assert_eq!(balanced_braces("a { b } c } d"), "a { b } c ");
    }

    #[test]
    fn command_hygiene_flags_role_from_body() {
        // The readur class: a command carries the new user's role.
        let bad = "pub enum Command {\n    Register { email: u64, role: Role },\n}";
        let hits = flagged_command_fields(bad);
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].1, "role");
    }

    #[test]
    fn command_hygiene_allows_reviewed_target() {
        // An admin action naming its target, explicitly reviewed.
        let ok = "pub enum Command {\n    SetRole { user: u64, role: Role }, // h5i-allow: privileged-field (admin sets target's role)\n}";
        assert!(flagged_command_fields(ok).is_empty());
    }

    #[test]
    fn command_hygiene_ignores_plain_fields() {
        let ok = "pub enum Command {\n    CreateDoc { project: u64, title: u64 },\n    AddMsg { conv: u64, user: u64 },\n}";
        assert!(flagged_command_fields(ok).is_empty(), "user/project/title are not privilege fields");
    }

    #[test]
    fn scanning_survives_wide_characters_and_a_trailing_fn() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join("h5i-app.toml"), "").unwrap();
        let server = d.path().join("server");
        std::fs::create_dir_all(server.join("src")).unwrap();
        std::fs::write(server.join("Cargo.toml"), "[package]\nname = \"s\"\n[dependencies]\naxum = \"0.8\"\n").unwrap();
        std::fs::write(server.join("src/main.rs"), "// every fn — one\n// fn é\nfn ").unwrap();
        let p = Project::load(&d.path().join("h5i-app.toml")).unwrap();
        assert!(route_coverage(&p).is_empty());
    }

    #[test]
    fn read_only_needs_a_proof() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join("h5i-app.toml"), "").unwrap();
        let server = d.path().join("server");
        std::fs::create_dir_all(server.join("src")).unwrap();
        std::fs::create_dir_all(d.path().join("proofs")).unwrap();
        std::fs::write(server.join("Cargo.toml"), "[package]\nname = \"s\"\n[dependencies]\naxum = \"0.8\"\n").unwrap();
        std::fs::write(server.join("src/lib.rs"), "impl TransactionalKernel for K {\n    fn read_only(c: &C) -> bool { k::read_only(c) }\n}\n").unwrap();
        let p = Project::load(&d.path().join("h5i-app.toml")).unwrap();
        assert_eq!(read_only_proof(&p).len(), 1);
        std::fs::write(d.path().join("proofs/ReadOnly.lean"), "-- ReadOnly.Sound, some day\n").unwrap();
        assert_eq!(read_only_proof(&p).len(), 1, "a comment is not a proof");
        std::fs::write(d.path().join("proofs/ReadOnly.lean"), "theorem ro : H5iAppLib.ReadOnly.Sound k t w := k_sound\n").unwrap();
        assert!(read_only_proof(&p).is_empty());
        assert_eq!(read_only_proof_notes(&p).1.len(), 1, "accepted, but its statement is not checked");
        // Named as the obligation: `check` holds it to the statement.
        std::fs::remove_file(d.path().join("proofs/ReadOnly.lean")).unwrap();
        std::fs::write(d.path().join("h5i-app.toml"), "[obligations]\nread-only = \"k.ro\"\n").unwrap();
        let p = Project::load(&d.path().join("h5i-app.toml")).unwrap();
        assert_eq!(read_only_proof_notes(&p), (Vec::new(), Vec::new()));
    }

    /// A kernel crate on the framework's real packages, with `extra` deps.
    fn kernel_manifest(extra: &str) -> String {
        let crates = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap().display().to_string();
        format!(
            "[package]\nname = \"k\"\nversion = \"0.0.0\"\nedition = \"2024\"\n[workspace]\n[dependencies]\n\
             h5i-app-core = {{ path = \"{crates}/h5i-app-core\" }}\nh5i-app-std = {{ path = \"{crates}/h5i-app-std\" }}\n{extra}"
        )
    }

    #[test]
    fn handlers_act_only_as_the_request_actor() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join("h5i-app.toml"), "[authz]\nguarded = [\"guarded_transition\"]\n").unwrap();
        let server = d.path().join("server");
        std::fs::create_dir_all(server.join("src")).unwrap();
        std::fs::create_dir_all(server.join("tests")).unwrap();
        std::fs::write(server.join("Cargo.toml"), "[package]\nname = \"s\"\n").unwrap();
        let p = Project::load(&d.path().join("h5i-app.toml")).unwrap();
        // The final review's mistakes: a route acting as another user, and an export of the snapshot.
        std::fs::write(
            server.join("src/lib.rs"),
            "async fn posts_of(app: A, actor: Actor<K>, user: u64) { app.engine().execute(&principal(1, user), &ListPosts).await; }\n\
             async fn export(app: A, a: Actor<K>) { app.engine().snapshot_for(a.principal(), &ListPosts).await; }\n",
        )
        .unwrap();
        let (bad, _) = actor_paths(&p);
        assert_eq!(bad.len(), 3, "{bad:?}");
        // Custom auth and migrations are allowed, and listed for review.
        std::fs::write(server.join("src/lib.rs"), "fn a(p: P) -> Actor<K> { Actor::assume_authenticated(p) }\nasync fn m(e: E) { e.migrate(&[]).await; }\n").unwrap();
        let (bad, notes) = actor_paths(&p);
        assert!(bad.is_empty(), "{bad:?}");
        assert_eq!(notes.len(), 2, "{notes:?}");
        // Tests may act as anyone.
        std::fs::write(server.join("src/lib.rs"), "").unwrap();
        std::fs::write(server.join("tests/t.rs"), "fn t(e: E) { e.snapshot(T(1)); }\n").unwrap();
        assert!(actor_paths(&p).0.is_empty());
    }

    #[test]
    fn framework_packages_are_the_framework() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join("h5i-app.toml"), "[extract]\ncrate = \"kernel\"\n[authz]\nguarded = [\"guarded_transition\"]\n").unwrap();
        let kernel = d.path().join("kernel");
        std::fs::create_dir_all(kernel.join("src")).unwrap();
        std::fs::write(kernel.join("src/lib.rs"), "").unwrap();
        std::fs::write(kernel.join("Cargo.toml"), kernel_manifest("")).unwrap();
        let p = Project::load(&d.path().join("h5i-app.toml")).unwrap();
        assert_eq!(crate::deps::framework_problems(&p).unwrap(), Vec::<String>::new());
        let crates = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap().display().to_string();
        // A `package =` rename puts another package behind the framework's name.
        let renamed = kernel_manifest(&format!("h5i_app_pg = {{ path = \"{crates}/h5i-app-sql\", package = \"h5i-app-sql\" }}\n"));
        std::fs::write(kernel.join("Cargo.toml"), renamed).unwrap();
        let bad = crate::deps::framework_problems(&p).unwrap();
        assert!(bad.iter().any(|b| b.contains("rename")), "{bad:?}");
        // A look-alike `h5i-app-sql` from somewhere else than `h5i-app-core`.
        let fake = d.path().join("fake/h5i-app-sql");
        std::fs::create_dir_all(fake.join("src")).unwrap();
        std::fs::write(fake.join("Cargo.toml"), "[package]\nname = \"h5i-app-sql\"\nversion = \"0.1.3\"\nedition = \"2024\"\n").unwrap();
        std::fs::write(fake.join("src/lib.rs"), "").unwrap();
        let swapped = kernel_manifest(&format!("h5i-app-sql = {{ path = \"{}\" }}\n", fake.display()));
        std::fs::write(kernel.join("Cargo.toml"), swapped).unwrap();
        let bad = crate::deps::framework_problems(&p).unwrap();
        assert!(bad.iter().any(|b| b.contains("h5i-app-sql") && b.contains("comes from")), "{bad:?}");
        // `extern crate` binds a framework name to another crate, the kernel
        // itself included, with Cargo's resolution unchanged.
        std::fs::write(kernel.join("Cargo.toml"), kernel_manifest("")).unwrap();
        for code in ["extern crate fake as h5i_app_core;\n", "mod m { extern crate self as h5i_app_std; }\n"] {
            std::fs::write(kernel.join("src/lib.rs"), code).unwrap();
            let bad = crate::deps::framework_problems(&p).unwrap();
            assert!(bad.len() == 1 && bad[0].contains("extern crate"), "{code}: {bad:?}");
        }
        std::fs::write(kernel.join("src/lib.rs"), "extern crate h5i_app_core;\nextern crate h5i_app_std as std_lib;\n").unwrap();
        assert_eq!(crate::deps::framework_problems(&p).unwrap(), Vec::<String>::new());
        std::fs::write(kernel.join("src/lib.rs"), "").unwrap();
        // A server in a workspace of its own resolves its own dependencies.
        let server = d.path().join("server");
        std::fs::create_dir_all(server.join("src")).unwrap();
        std::fs::write(server.join("src/main.rs"), "fn main() {}\n").unwrap();
        let own = kernel_manifest(&format!("h5i-app-sql = {{ path = \"{}\" }}\n", fake.display())).replace("name = \"k\"", "name = \"srv\"");
        std::fs::write(server.join("Cargo.toml"), own).unwrap();
        let bad = crate::deps::framework_problems(&p).unwrap();
        assert!(bad.iter().any(|b| b.starts_with("srv:") && b.contains("comes from")), "{bad:?}");
        std::fs::remove_dir_all(&server).unwrap();
        // The theorems' subject is fixed.
        std::fs::write(d.path().join("h5i-app.toml"), "[extract]\ncrate = \"kernel\"\n[authz]\nguarded = [\"reviewed_transition\"]\n").unwrap();
        assert!(Project::load(&d.path().join("h5i-app.toml")).is_err());
    }

    #[test]
    fn authz_projects_write_no_kernel_or_store() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join("h5i-app.toml"), "[authz]\nguarded = [\"guarded_transition\"]\n").unwrap();
        let server = d.path().join("server");
        std::fs::create_dir_all(server.join("src")).unwrap();
        std::fs::write(server.join("Cargo.toml"), "[package]\nname = \"s\"\n").unwrap();
        let lib = server.join("src/lib.rs");
        let p = Project::load(&d.path().join("h5i-app.toml")).unwrap();
        // The intended server: the kernel's `App` and the generated store.
        std::fs::write(&lib, "pub type Forum = k::App;\nk::forum_tables!(Forum, store ForumStore);\n").unwrap();
        assert!(guarded_wiring(&p).is_empty(), "{:?}", guarded_wiring(&p));
        // The kernel must build `App` with `authz_kernel!`, exactly once.
        std::fs::write(d.path().join("h5i-app.toml"), "[extract]\ncrate = \"kernel\"\n[authz]\nguarded = [\"guarded_transition\"]\n").unwrap();
        let kernel = d.path().join("kernel");
        std::fs::create_dir_all(kernel.join("src")).unwrap();
        std::fs::write(kernel.join("Cargo.toml"), kernel_manifest("")).unwrap();
        let p = Project::load(&d.path().join("h5i-app.toml")).unwrap();
        for (code, want) in [
            ("h5i_app_std::authz_kernel! { Forum { } }\n", 0),
            ("macro_rules! mine { () => {} }\nmine!();\npub type App = h5i_app_core::Authz<Lax>;\n", 1),
        ] {
            std::fs::write(kernel.join("src/lib.rs"), code).unwrap();
            assert_eq!(guarded_wiring(&p).len(), want, "{code}: {:?}", guarded_wiring(&p));
        }
        // In a module, or under `cfg`, a decoy at the root would be what is proven.
        for code in [
            "pub fn guarded_transition() {}\nmod run { h5i_app_std::authz_kernel! { Forum { } } }\n",
            "#[cfg(any())]\nh5i_app_std::authz_kernel! { Forum { } }\n",
        ] {
            std::fs::write(kernel.join("src/lib.rs"), code).unwrap();
            let bad = guarded_wiring(&p);
            assert!(bad.iter().any(|b| b.contains("top level of the crate root")), "{code}: {bad:?}");
        }
        std::fs::write(kernel.join("src/lib.rs"), "h5i_app_std::authz_kernel! { Forum { } }\n").unwrap();
        // Each hand-written impl is flagged, under any path spelling and past a test module.
        for (code, what) in [
            ("#[cfg(test)]\nmod t {}\nimpl ::h5i_app_core::TransactionalKernel for Mine {}\n", "TransactionalKernel"),
            ("impl Store<App> for MyStore {}\n", "Store"),
            ("use h5i_app_core::AuthzKernel as AK;\nimpl AK for Mine {}\n", "AuthzKernel"),
        ] {
            std::fs::write(&lib, code).unwrap();
            let bad = guarded_wiring(&p);
            assert_eq!(bad.len(), 1, "{what}: {bad:?}");
            assert!(bad[0].contains(&format!("impl {what}")), "{bad:?}");
        }
        // Without `[authz]`, writing them is how an app works.
        std::fs::write(d.path().join("h5i-app.toml"), "").unwrap();
        let p = Project::load(&d.path().join("h5i-app.toml")).unwrap();
        assert!(guarded_wiring(&p).is_empty());
    }

    #[test]
    fn read_only_seen_past_a_test_module() {
        // On main, lint read the whole file; a `cfg(test)` module above the
        // impl must not hide an unproven `read_only`, with or without [authz].
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join("h5i-app.toml"), "").unwrap();
        let server = d.path().join("server");
        std::fs::create_dir_all(server.join("src")).unwrap();
        std::fs::create_dir_all(d.path().join("proofs")).unwrap();
        std::fs::write(server.join("Cargo.toml"), "[package]\nname = \"s\"\n").unwrap();
        std::fs::write(server.join("src/lib.rs"), "#[cfg(test)]\nmod t {}\nimpl TransactionalKernel for K {\n    fn read_only(c: &C) -> bool { true }\n}\n").unwrap();
        let p = Project::load(&d.path().join("h5i-app.toml")).unwrap();
        assert_eq!(read_only_proof(&p).len(), 1);
        // The exemption for h5i-app-core's `Authz<T>` is not one for a type an
        // app names `Authz`.
        std::fs::write(server.join("src/lib.rs"), "impl<T> TransactionalKernel for Authz<T> {\n    fn read_only(c: &C) -> bool { true }\n}\n").unwrap();
        assert_eq!(read_only_proof(&p).len(), 1);
    }

    #[test]
    fn route_without_actor_is_flagged() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join("h5i-app.toml"), "").unwrap();
        let server = d.path().join("server");
        std::fs::create_dir_all(server.join("src")).unwrap();
        std::fs::write(server.join("Cargo.toml"), "[package]\nname = \"s\"\n[dependencies]\naxum = \"0.8\"\n").unwrap();
        std::fs::write(
            server.join("src/main.rs"),
            "fn ok(a: Actor<K>) {}\nfn open() {}\nfn r() { route(\"/a\", post(ok)); route(\"/b\", post(open)); }\n",
        )
        .unwrap();
        let p = Project::load(&d.path().join("h5i-app.toml")).unwrap();
        let bad = route_coverage(&p);
        assert_eq!(bad.len(), 1, "{bad:?}");
        assert!(bad[0].contains("post(open)"));
    }
}
