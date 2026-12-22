//! darui — keyboard-only drag & drop.
mod dnd;
mod filer;
mod input;
mod pack;
mod state;
mod transform;

use std::{
    io::Write,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    thread::sleep,
    time::Duration,
};

use anyhow::{bail, Context, Result};
use evdev::Key;
use state::{Config, State};

const HELP: &str = "\
darui — keyboard-only drag & drop

USAGE:
  darui add [--append] [--all] [--include-git] <path>...
        stage files/dirs (replaces the stage; --append adds to it)
        --all: for a dir, stage every file inside instead of the dir
               (.git, .gitignore… skipped unless --include-git)
  darui add --clip [--append] stage the image on the clipboard (e.g. a grim screenshot)
                            as a PNG file in ~/.local/state/darui/clips (20 newest kept)
  darui add --history N [--append]  put saved set N back on the stage
  darui pick [--append] [dir]  TUI file picker (default dir: current, else ~); stages the choice
        --drop [drop options]: after picking, drop into the window that had focus
        --history [N]: open on the history screen (at set N)
        (e.g. darui pick --drop --at hint); exit code 2 when cancelled, so `darui pick && darui drop` skips the drop
        ↑↓ move  ←→/Backspace/Alt+↑ dir  letter: jump to initial  / filter
        Space mark  Ctrl+A all  Enter confirm  Shift+Enter stage item under cursor
        Ctrl+H hidden  Esc clear filter / quit  Tab filer <-> history
        history screen: → into a set's files, ← back to sets; Space/Enter on a set = all its files
  darui list                show the stage and saved sets (1 = newest)
  darui clear [--history [N]]  empty the stage; --history: delete all saved sets, or only set N
  darui drop [--at text|mouse|hint] [--zip] [--history N]
        drop the stage; if the stage is empty, re-drop the last set
        text (default): paste into the focused input (Ctrl+V)
        mouse: onto the window under the mouse (window must be active)
        hint: letter grid; type row+column letters (Esc cancel, Backspace undo),
              the pointer moves there and drops (window must be active)
        --zip: pack everything into one zip first
        image options (originals untouched; png/jpg/webp only):
          --resize PX     shrink so the long edge is at most PX
          --quality Q     convert to JPEG at quality Q (1-100)
          --strip         remove EXIF/metadata (location, camera…)
        --rename TPL      e.g. {date}_{name}   vars: {name} {ext} {date} {time} {n}

YAZI (~/.config/yazi/keymap.toml, inside [mgr] prepend_keymap = [ … ]):
  { on = [\"c\", \"d\"], run = 'shell -- darui add %s', desc = \"darui: stage selected\" },

--notify (any command): show a desktop notification (default off)

SHORT OPTIONS (can be combined, e.g. -az):
  -a --append  -A --all  -c --clip  -d --drop  -H --history  -n --notify
  -t --at  -z --zip  -s --strip  -r --rename  -R --resize  -q --quality

ENV:
  DARUI_DRAG_WAIT_MS  wait before releasing a drag (default 800); raise it if drops are missed
  DARUI_DEBUG         print drag debug output

CONFIG: ~/.config/darui/config.toml
  history_limit = 3   notify = false   include_git = false
  restore_clipboard = true   (after --at text, put your previous text back)
";

fn main() {
    if let Err(e) = run() {
        eprintln!("darui: {e:#}");
        if Config::load().notify || expand_short(std::env::args().collect()).iter().any(|a| a == "--notify") { notify(&format!("error: {e:#}")); }
        std::process::exit(1);
    }
}

fn run() -> Result<()> {
    let args = expand_short(std::env::args().skip(1).collect());
    let Some(cmd) = args.first() else { print!("{HELP}"); return Ok(()) };
    let rest = &args[1..];
    let flag = |f: &str| rest.iter().any(|a| a == f);
    let mut cfg = Config::load();
    if flag("--notify") { cfg.notify = true }
    let mut st = State::load();

    match cmd.as_str() {
        "add" => {
            let paths: Vec<&String> = rest.iter().filter(|a| !a.starts_with("--")).collect();
            if flag("--clip") {
                let p = clip_image()?;
                println!("saved {}", p.display());
                return stage(&mut st, vec![p], !flag("--append"), &cfg);
            }
            if let Some(i) = rest.iter().position(|a| a == "--history") {
                let n: usize = rest.get(i + 1).and_then(|v| v.parse().ok()).context("--history needs a number")?;
                let set = st.history.get(n.wrapping_sub(1)).cloned().context("no such history entry")?;
                return stage(&mut st, set, !flag("--append"), &cfg);
            }
            if paths.is_empty() { bail!("add: no paths given") }
            let include_git = flag("--include-git") || cfg.include_git;
            let mut new = Vec::new();
            for p in paths {
                let p = std::fs::canonicalize(p).with_context(|| format!("not found: {p}"))?;
                if flag("--all") && p.is_dir() { new.extend(pack::all_files(&p, include_git)) }
                else { new.push(p) }
            }
            stage(&mut st, new, !flag("--append"), &cfg)?;
        }
        "pick" => {
            // `--drop [drop options]`: everything after --drop goes to `darui drop`
            let dpos = rest.iter().position(|a| a == "--drop");
            let mine = &rest[..dpos.unwrap_or(rest.len())];
            // `--history [N]`: open the history screen (at set N)
            let hpos = mine.iter().position(|a| a == "--history");
            let hnum = hpos.and_then(|i| mine.get(i + 1)).and_then(|v| v.parse::<usize>().ok());
            let open_hist = hpos.map(|_| hnum.unwrap_or(1).saturating_sub(1));
            let skip = hnum.and(hpos).map(|i| i + 1);
            let dir = mine.iter().enumerate()
                .find(|(i, a)| !a.starts_with("--") && Some(*i) != skip).map(|(_, a)| PathBuf::from(a))
                .unwrap_or_else(start_dir);
            match filer::pick(&dir, st.history.clone(), open_hist)? {
                Some(paths) => {
                    stage(&mut st, paths, !flag("--append"), &cfg)?;
                    if let Some(i) = dpos { spawn_drop(&rest[i + 1..], cfg.notify)? }
                }
                None => { println!("cancelled"); std::process::exit(2) }
            }
        }
        "list" => {
            println!("stage:");
            if st.stage.is_empty() { println!("   (empty)") }
            for p in &st.stage { println!("   {}", p.display()) }
            println!("history:");
            if st.history.is_empty() { println!("   (empty)") }
            for (i, set) in st.history.iter().enumerate() {
                println!(" {}:", i + 1);
                for p in set { println!("   {}", p.display()) }
            }
        }
        "clear" => {
            if let Some(i) = rest.iter().position(|a| a == "--history") {
                let msg = match rest.get(i + 1).and_then(|v| v.parse::<usize>().ok()) {
                    Some(n) => {
                        if n == 0 || n > st.history.len() { bail!("no such history entry") }
                        st.history.remove(n - 1);
                        format!("history set {n} deleted")
                    }
                    None => { st.history.clear(); "history cleared".into() }
                };
                st.save()?;
                println!("{msg}");
                if cfg.notify { notify(&msg) }
            } else {
                st.stage.clear(); st.save()?; if cfg.notify { notify("stage cleared") }
            }
        }
        "drop" => drop(&mut st, rest, &cfg)?,
        "-h" | "--help" | "help" => print!("{HELP}"),
        c => bail!("unknown command '{c}' (see darui --help)"),
    }
    Ok(())
}

/// Default dir for `pick`: the current dir, or ~ when there is none
/// (e.g. launched from a compositor key, where cwd is / or unusable).
fn start_dir() -> PathBuf {
    let home = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_else(|| "/".into());
    match std::env::current_dir() {
        Ok(d) if d != Path::new("/") && d.is_dir() => d,
        _ => home,
    }
}

/// Run `darui drop` detached after a short delay, so the picker's terminal can
/// close first and focus returns to the window you came from.
fn spawn_drop(opts: &[String], notify: bool) -> Result<()> {
    let exe = std::env::current_exe()?;
    let mut c = Command::new("setsid");
    c.args(["-f", "sh", "-c", "sleep 0.3; exec \"$0\" drop \"$@\""]).arg(exe).args(opts);
    if notify { c.arg("--notify"); }
    let log = std::fs::File::create("/tmp/darui-drop.log")?;
    c.stdin(Stdio::null()).stdout(log.try_clone()?).stderr(log).spawn()
        .context("setsid not found")?.wait()?;
    Ok(())
}

/// Short options → long ones. Flags can be combined (-az). After `--drop`,
/// arguments are passed on to `darui drop` and expanded there.
const SHORT: &[(char, &str)] = &[
    ('a', "--append"), ('A', "--all"), ('c', "--clip"), ('d', "--drop"),
    ('H', "--history"), ('t', "--at"), ('z', "--zip"), ('n', "--notify"),
    ('s', "--strip"), ('r', "--rename"), ('R', "--resize"), ('q', "--quality"),
];
fn expand_short(args: Vec<String>) -> Vec<String> {
    let mut out = Vec::new();
    for a in args {
        let b = a.as_bytes();
        let shortish = b.len() >= 2 && b[0] == b'-' && b[1] != b'-' && !b[1].is_ascii_digit();
        let all_known = shortish && a[1..].chars().all(|c| SHORT.iter().any(|(k, _)| *k == c));
        if all_known {
            for c in a[1..].chars() { out.push(SHORT.iter().find(|(k, _)| *k == c).unwrap().1.to_string()) }
        } else { out.push(a) }
    }
    out
}

fn stage(st: &mut State, new: Vec<PathBuf>, replace: bool, cfg: &Config) -> Result<()> {
    if replace { st.stage.clear() }
    for p in new { if !st.stage.contains(&p) { st.stage.push(p) } }
    st.save()?;
    let msg = format!("{} item(s) staged", st.stage.len());
    println!("{msg}");
    if cfg.notify { notify(&msg) }
    Ok(())
}

fn drop(st: &mut State, rest: &[String], cfg: &Config) -> Result<()> {
    let opt = |name: &str| rest.iter().position(|a| a == name).and_then(|i| rest.get(i + 1)).cloned();
    let at = opt("--at").unwrap_or("text".into());
    let zip = rest.iter().any(|a| a == "--zip");

    let (items, from_stage) = if let Some(n) = opt("--history") {
        let n: usize = n.parse().context("--history needs a number")?;
        (st.history.get(n.wrapping_sub(1)).cloned().context("no such history entry")?, false)
    } else if !st.stage.is_empty() {
        (st.stage.clone(), true)
    } else {
        (st.history.first().cloned().context("stage and history are empty — `darui add` first")?, false)
    };
    for p in &items { if !p.exists() { bail!("file is gone: {}", p.display()) } }

    pack::cleanup();
    let num = |n: &str| -> Result<Option<u32>> {
        opt(n).map(|v| v.parse::<u32>().with_context(|| format!("{n} needs a number"))).transpose()
    };
    let t = transform::Opts {
        resize: num("--resize")?,
        quality: num("--quality")?.map(|q| q.min(100) as u8),
        strip: rest.iter().any(|a| a == "--strip"),
        rename: opt("--rename"),
    };
    let changed = transform::apply(&items, &t, &pack::tmp_dir())?;
    let to_send = if zip { vec![pack::zip(&changed, cfg.include_git)?] } else { changed };
    let uris: String = to_send.iter().map(|p| uri_encode(p) + "\r\n").collect();

    let mut dev = input::device()?;
    input::wait_keys_released();
    match at.as_str() {
        "mouse" => dnd::drop_at_mouse(uris, to_send.len(), &mut dev)?,
        "text" => paste_files(&uris, &mut dev, cfg.restore_clipboard)?,
        "hint" => dnd::drop_at_hint(uris, &mut dev)?,
        a => bail!("--at must be text, mouse or hint (got {a})"),
    }

    if from_stage { st.stage.clear() }
    st.push_history(items, cfg.history_limit);
    st.save()?;
    if cfg.notify { notify(&format!("dropped {} item(s)", to_send.len())) }
    Ok(())
}

/// Put file URIs on the clipboard and press Ctrl+V. Afterwards the previous text
/// clipboard is restored (unless restore_clipboard = false).
/// Both writes use --sensitive so clipboard history managers (cliphist) skip them.
/// (No --paste-once: Chrome reads the clipboard early, which used up the one paste.)
fn paste_files(uris: &str, dev: &mut evdev::uinput::VirtualDevice, restore: bool) -> Result<()> {
    let prev = if restore {
        Command::new("wl-paste").args(["--no-newline", "--type", "text/plain"]).output().ok()
            .filter(|o| o.status.success() && !o.stdout.is_empty()).map(|o| o.stdout)
    } else { None };
    let mut child = Command::new("wl-copy")
        .args(["--sensitive", "--type", "text/uri-list"])
        .stdin(Stdio::piped())
        .spawn()
        .context("wl-copy not found (install wl-clipboard)")?;
    child.stdin.take().unwrap().write_all(uris.as_bytes())?;
    child.wait()?; // wl-copy forks a server and the parent returns
    sleep(Duration::from_millis(80));
    input::ctrl(dev, Key::KEY_V)?;
    if let Some(prev) = prev {
        sleep(Duration::from_millis(700)); // let the app finish reading the files
        let mut c = Command::new("wl-copy").arg("--sensitive").stdin(Stdio::piped()).spawn()?;
        c.stdin.take().unwrap().write_all(&prev)?;
        c.wait()?;
    }
    Ok(())
}

/// Save the image currently on the clipboard to a file and return its path.
fn clip_image() -> Result<PathBuf> {
    let types = Command::new("wl-paste").arg("--list-types").output()
        .context("wl-paste not found (install wl-clipboard)")?;
    let types = String::from_utf8_lossy(&types.stdout);
    let mime = types.lines().find(|t| *t == "image/png")
        .or_else(|| types.lines().find(|t| t.starts_with("image/")))
        .context("no image on the clipboard")?
        .to_string();
    let ext = mime.trim_start_matches("image/").replace("jpeg", "jpg");
    let img = Command::new("wl-paste").args(["--type", &mime]).output()?;
    if img.stdout.is_empty() { bail!("clipboard image is empty") }

    let dir = state::clips_dir();
    std::fs::create_dir_all(&dir)?;
    let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH)?.as_secs();
    let out = dir.join(format!("clip-{secs}.{ext}"));
    std::fs::write(&out, &img.stdout)?;

    // keep only the 20 newest clips
    let mut all: Vec<_> = std::fs::read_dir(&dir)?.flatten().map(|e| e.path()).collect();
    all.sort();
    let n = all.len();
    for old in all.into_iter().take(n.saturating_sub(20)) { let _ = std::fs::remove_file(old); }
    Ok(out)
}

fn uri_encode(p: &Path) -> String {
    let mut s = String::from("file://");
    for b in p.as_os_str().as_encoded_bytes() {
        if b.is_ascii_alphanumeric() || b"/-_.~".contains(b) { s.push(*b as char) }
        else { s.push_str(&format!("%{b:02X}")) }
    }
    s
}

fn notify(msg: &str) {
    let _ = Command::new("notify-send").args(["-a", "darui", "darui", msg]).spawn();
}
