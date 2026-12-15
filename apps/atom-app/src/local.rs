//! "This computer" on desktop: the app starts `atom serve --local` itself and
//! talks to it like to any paired computer, over loopback with a secret that
//! lives only as long as that process.
use crate::client::{Conn, Res, unhex};
use std::io::BufRead;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::Mutex;

static CHILD: Mutex<Option<Child>> = Mutex::new(None);

/// The atom CLI: $ATOM_BIN, next to this app, on PATH, or where the installers put it.
pub fn find_atom() -> Option<PathBuf> {
    let exe = if cfg!(windows) { "atom.exe" } else { "atom" };
    if let Some(p) = std::env::var_os("ATOM_BIN").map(PathBuf::from).filter(|p| p.is_file()) {
        return Some(p);
    }
    let mut cands: Vec<PathBuf> = vec![];
    if let Ok(me) = std::env::current_exe() {
        if let Some(d) = me.parent() {
            cands.push(d.join(exe));
            // Inside a macOS .app bundle: Contents/MacOS/atom
            cands.push(d.join("../Resources").join(exe));
        }
    }
    if let Some(path) = std::env::var_os("PATH") {
        cands.extend(std::env::split_paths(&path).map(|d| d.join(exe)));
    }
    let home = std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" }).map(PathBuf::from);
    if let Some(h) = home {
        cands.push(h.join(".local").join("bin").join(exe));
        cands.push(h.join(".cargo").join("bin").join(exe));
    }
    for p in ["/opt/homebrew/bin/atom", "/usr/local/bin/atom"] {
        cands.push(PathBuf::from(p));
    }
    cands.into_iter().find(|p| p.is_file())
}

pub fn start() -> Res<Conn> {
    let atom = find_atom().ok_or("the atom command-line tool isn't installed here (see github.com/riz3y0/atom#install)")?;
    stop();
    let home = std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" }).map(PathBuf::from).unwrap_or_else(|| ".".into());
    let mut c = Command::new(&atom);
    c.args(["serve", "--local"]).current_dir(home).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null());
    if let Some(path) = login_path() {
        c.env("PATH", path);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt as _;
        c.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    let mut child = c.spawn().map_err(|e| format!("{}: {e}", atom.display()))?;
    let out = child.stdout.take().ok_or("no output from atom")?;
    let mut line = String::new();
    std::io::BufReader::new(out).read_line(&mut line).map_err(|e| e.to_string())?;
    let v: serde_json::Value = serde_json::from_str(line.trim()).map_err(|_| {
        "this atom is too old for the app (it has no `serve --local`): run `atom update`".to_string()
    })?;
    let conn = Conn {
        url: v["url"].as_str().ok_or("bad answer from atom")?.into(),
        peer: v["peer"].as_str().unwrap_or("local-app").into(),
        secret: unhex(v["secret"].as_str().unwrap_or("")).ok_or("bad answer from atom")?,
    };
    *CHILD.lock().unwrap() = Some(child);
    Ok(conn)
}

/// Closing its stdin ends `atom serve --local` and every session it runs.
pub fn stop() {
    if let Some(mut c) = CHILD.lock().unwrap().take() {
        drop(c.stdin.take());
        let t = std::time::Instant::now();
        while t.elapsed() < std::time::Duration::from_secs(2) {
            if matches!(c.try_wait(), Ok(Some(_))) {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        let _ = c.kill();
        let _ = c.wait();
    }
}

/// Started from Finder or an app menu, the app gets a bare PATH (/usr/bin:/bin…), so
/// atom's commands wouldn't find cargo, node or brew. Ask the login shell for the PATH
/// a terminal would have. Not needed when started from a terminal.
#[cfg(unix)]
fn login_path() -> Option<String> {
    if std::env::var_os("TERM").is_some() {
        return None;
    }
    let shell = std::env::var("SHELL").ok().filter(|s| s.starts_with('/')).unwrap_or_else(|| "/bin/sh".into());
    let mut child = Command::new(shell)
        .args(["-l", "-c", "printf '%s' \"$PATH\""])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    // A slow or interactive profile mustn't hold up the app.
    let t = std::time::Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) if t.elapsed() < std::time::Duration::from_secs(3) => std::thread::sleep(std::time::Duration::from_millis(20)),
            _ => {
                let _ = child.kill();
                return None;
            }
        }
    }
    let mut out = String::new();
    std::io::Read::read_to_string(&mut child.stdout.take()?, &mut out).ok()?;
    let out = out.trim().to_string();
    (out.contains('/') && !out.contains('\n')).then_some(out)
}

#[cfg(not(unix))]
fn login_path() -> Option<String> {
    None
}
