//! `darui pick`: small TUI file picker (Nerd Font icons). Returns the chosen paths.
use std::{
    collections::BTreeSet,
    fs,
    path::{Path, PathBuf},
};

use anyhow::Result;
use crossterm::event::{self, Event, KeyCode, KeyEventKind, KeyModifiers};
use ratatui::{
    layout::{Constraint, Layout},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, List, ListItem, ListState, Paragraph},
    DefaultTerminal,
};

struct Entry { path: PathBuf, name: String, dir: bool }

struct Picker {
    cwd: PathBuf,
    entries: Vec<Entry>,
    state: ListState,
    selected: BTreeSet<PathBuf>,
    hidden: bool,
    query: String,
    filtering: bool,
    // history screen
    hist: Vec<Vec<PathBuf>>,
    in_hist: bool,
    hset: usize,
    hfile: Option<usize>,
    hstate: ListState,
}

fn icon(e: &Entry) -> (&'static str, Color) {
    if e.dir { return ("\u{f07b}", Color::Blue) }
    let ext = e.path.extension().and_then(|x| x.to_str()).unwrap_or("").to_ascii_lowercase();
    match ext.as_str() {
        "png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp" | "svg" => ("\u{f1c5}", Color::Magenta),
        "zip" | "gz" | "tgz" | "xz" | "7z" | "rar" | "tar" | "zst" => ("\u{f410}", Color::Red),
        "pdf" => ("\u{f1c1}", Color::Red),
        "md" => ("\u{f48a}", Color::White),
        "txt" | "log" => ("\u{f15c}", Color::White),
        "rs" => ("\u{e7a8}", Color::LightRed),
        "py" => ("\u{e73c}", Color::Yellow),
        "js" | "ts" => ("\u{e74e}", Color::Yellow),
        "html" | "css" => ("\u{e736}", Color::LightRed),
        "json" | "toml" | "yaml" | "yml" => ("\u{e615}", Color::Gray),
        "mp3" | "wav" | "flac" | "ogg" => ("\u{f001}", Color::Cyan),
        "mp4" | "mkv" | "webm" | "mov" => ("\u{f03d}", Color::Cyan),
        "blend" => ("\u{f1b2}", Color::LightYellow),
        _ => ("\u{f15b}", Color::Gray),
    }
}

impl Picker {
    fn load(&mut self, focus: Option<&Path>) {
        let mut v: Vec<Entry> = fs::read_dir(&self.cwd).map(|rd| rd.flatten().filter_map(|d| {
            let name = d.file_name().to_string_lossy().into_owned();
            if !self.hidden && name.starts_with('.') { return None }
            if !self.query.is_empty() && !name.to_lowercase().contains(&self.query.to_lowercase()) { return None }
            let path = d.path();
            Some(Entry { dir: path.is_dir(), path, name })
        }).collect()).unwrap_or_default();
        v.sort_by(|a, b| b.dir.cmp(&a.dir).then(a.name.to_lowercase().cmp(&b.name.to_lowercase())));
        let idx = focus.and_then(|f| v.iter().position(|e| e.path == f)).unwrap_or(0);
        self.entries = v;
        self.state.select(if self.entries.is_empty() { None } else { Some(idx) });
    }
    fn cur(&self) -> Option<&Entry> { self.state.selected().and_then(|i| self.entries.get(i)) }
    fn step(&mut self, d: isize) {
        let n = self.entries.len() as isize;
        if n == 0 { return }
        let i = self.state.selected().unwrap_or(0) as isize;
        self.state.select(Some((i + d).clamp(0, n - 1) as usize));
    }
    /// Next entry (after the cursor, wrapping) whose name starts with `c`.
    fn jump_initial(&mut self, c: char) {
        let c = c.to_lowercase().next().unwrap_or(c);
        let n = self.entries.len();
        let i = self.state.selected().unwrap_or(0);
        if let Some(j) = (1..=n).map(|d| (i + d) % n)
            .find(|&j| self.entries[j].name.to_lowercase().starts_with(c)) { self.state.select(Some(j)) }
    }
    /// History: paths under the cursor (whole set, or one file). Missing files skipped.
    fn hist_targets(&self) -> Vec<PathBuf> {
        let Some(set) = self.hist.get(self.hset) else { return vec![] };
        let v: Vec<PathBuf> = match self.hfile { Some(f) => set.get(f).cloned().into_iter().collect(), None => set.clone() };
        v.into_iter().filter(|p| p.exists()).collect()
    }
    fn hist_step(&mut self, d: isize) {
        match self.hfile {
            None => { let n = self.hist.len() as isize; if n > 0 { self.hset = (self.hset as isize + d).clamp(0, n - 1) as usize } }
            Some(f) => { let n = self.hist[self.hset].len() as isize; self.hfile = Some((f as isize + d).clamp(0, n - 1) as usize) }
        }
    }
    fn refilter(&mut self) { let c = self.cur().map(|e| e.path.clone()); self.load(c.as_deref()) }
    fn enter(&mut self, dir: PathBuf) { self.query.clear(); self.filtering = false; self.cwd = dir; self.load(None) }
    fn up_dir(&mut self) {
        if let Some(p) = self.cwd.parent().map(Path::to_path_buf) {
            self.query.clear(); self.filtering = false;
            let old = std::mem::replace(&mut self.cwd, p);
            self.load(Some(&old));
        }
    }
}

/// Run the picker. Ok(None) = cancelled.
/// `open_hist`: Some(i) = start on the history screen at set i (0-based).
pub fn pick(start: &Path, hist: Vec<Vec<PathBuf>>, open_hist: Option<usize>) -> Result<Option<Vec<PathBuf>>> {
    let hset = open_hist.unwrap_or(0).min(hist.len().saturating_sub(1));
    let mut p = Picker {
        cwd: fs::canonicalize(start)?, entries: vec![], state: ListState::default(),
        selected: BTreeSet::new(), hidden: false, query: String::new(), filtering: false,
        hist, in_hist: open_hist.is_some(), hset, hfile: None, hstate: ListState::default(),
    };
    p.load(None);
    let mut term = ratatui::init();
    // Ask the terminal to report Ctrl+H separately from Backspace (kitty protocol;
    // supported by kitty, foot, wezterm, ghostty, alacritty).
    use crossterm::event::{KeyboardEnhancementFlags as F, PushKeyboardEnhancementFlags, PopKeyboardEnhancementFlags};
    let enh = crossterm::execute!(std::io::stdout(), PushKeyboardEnhancementFlags(F::DISAMBIGUATE_ESCAPE_CODES)).is_ok();
    let r = run(&mut term, &mut p);
    if enh { let _ = crossterm::execute!(std::io::stdout(), PopKeyboardEnhancementFlags); }
    ratatui::restore();
    r
}

fn run(term: &mut DefaultTerminal, p: &mut Picker) -> Result<Option<Vec<PathBuf>>> {
    loop {
        term.draw(|f| {
            let [top, mid, bot] = Layout::vertical(
                [Constraint::Length(1), Constraint::Min(1), Constraint::Length(1)]).areas(f.area());
            if p.in_hist { draw_hist(f, p, top, mid, bot); return }
            f.render_widget(Paragraph::new(Line::from(vec![
                Span::styled(" \u{f07c} ", Style::new().fg(Color::Blue)),
                Span::styled(p.cwd.display().to_string(), Style::new().add_modifier(Modifier::BOLD)),
            ])), top);
            let items: Vec<ListItem> = p.entries.iter().map(|e| {
                let (ic, col) = icon(e);
                let sel = p.selected.contains(&e.path);
                let mark = if sel { Span::styled("\u{f00c} ", Style::new().fg(Color::Green)) } else { Span::raw("  ") };
                let name = if e.dir { format!("{}/", e.name) } else { e.name.clone() };
                let mut st = Style::new();
                if sel { st = st.fg(Color::Green) } else if e.dir { st = st.fg(Color::Blue) }
                ListItem::new(Line::from(vec![mark, Span::styled(format!("{ic} "), Style::new().fg(col)), Span::styled(name, st)]))
            }).collect();
            f.render_stateful_widget(
                List::new(items).block(Block::new())
                    .highlight_style(Style::new().bg(Color::Cyan).fg(Color::Black).add_modifier(Modifier::BOLD)),
                mid, &mut p.state);
            let status = if p.filtering || !p.query.is_empty() {
                Paragraph::new(format!(" /{}{}   Enter confirm  Esc clear", p.query, if p.filtering { "▏" } else { "" }))
                    .style(Style::new().fg(Color::Yellow))
            } else {
                Paragraph::new(format!(
                    " {} selected │ ↑/↓ Select  ←/→ Parent/Enter  Enter Confirm  Shift+Enter This item  Space Mark  ^A All  ^H Hidden  / Filter  Tab History  Esc Close",
                    p.selected.len())).style(Style::new().fg(Color::DarkGray))
            };
            f.render_widget(status, bot);
        })?;

        let Event::Key(k) = event::read()? else { continue };
        if k.kind != KeyEventKind::Press { continue }
        let ctrl = k.modifiers.contains(KeyModifiers::CONTROL);
        let page = term.size()?.height.saturating_sub(3) as isize;

        let shift = k.modifiers.contains(KeyModifiers::SHIFT);
        let alt = k.modifiers.contains(KeyModifiers::ALT);
        if p.filtering {
            match k.code {
                KeyCode::Esc => { p.query.clear(); p.filtering = false; p.refilter(); continue }
                KeyCode::Backspace => { p.query.pop(); p.refilter(); continue }
                KeyCode::Char(c) if !ctrl && !alt => { p.query.push(c); p.refilter(); continue }
                _ => {}
            }
        }

        if k.code == KeyCode::Tab { p.in_hist = !p.in_hist; p.filtering = false; continue }
        if p.in_hist {
            match k.code {
                KeyCode::Esc => return Ok(None),
                KeyCode::Char('c') if ctrl => return Ok(None),
                KeyCode::Down => p.hist_step(1),
                KeyCode::Up => p.hist_step(-1),
                KeyCode::Home => p.hist_step(isize::MIN / 2),
                KeyCode::End => p.hist_step(isize::MAX / 2),
                KeyCode::Right => if p.hfile.is_none() && p.hist.get(p.hset).is_some_and(|s| !s.is_empty()) { p.hfile = Some(0) },
                KeyCode::Left | KeyCode::Backspace => p.hfile = None,
                KeyCode::Char(' ') => {
                    let t = p.hist_targets();
                    if !t.is_empty() && t.iter().all(|x| p.selected.contains(x)) { for x in &t { p.selected.remove(x); } }
                    else { p.selected.extend(t) }
                    p.hist_step(1);
                }
                KeyCode::Enter => {
                    if !p.selected.is_empty() { return Ok(Some(p.selected.iter().cloned().collect())) }
                    let t = p.hist_targets();
                    if !t.is_empty() { return Ok(Some(t)) }
                }
                _ => {}
            }
            continue
        }
        match k.code {
            KeyCode::Esc if !p.query.is_empty() => { p.query.clear(); p.refilter() }
            KeyCode::Esc => return Ok(None),
            KeyCode::Up if alt => p.up_dir(),
            KeyCode::Char('c') if ctrl => return Ok(None),
            KeyCode::Char('h') if ctrl => {
                p.hidden = !p.hidden;
                let f = p.cur().map(|e| e.path.clone());
                p.load(f.as_deref());
            }
            KeyCode::Char('a') if ctrl => {
                let all: Vec<PathBuf> = p.entries.iter().map(|e| e.path.clone()).collect();
                if all.iter().all(|x| p.selected.contains(x)) { for x in &all { p.selected.remove(x); } }
                else { p.selected.extend(all) }
            }
            KeyCode::Down => p.step(1),
            KeyCode::Up => p.step(-1),
            KeyCode::PageDown => p.step(page),
            KeyCode::PageUp => p.step(-page),
            KeyCode::Home => p.step(isize::MIN / 2),
            KeyCode::End => p.step(isize::MAX / 2),
            KeyCode::Left | KeyCode::Backspace => p.up_dir(),
            KeyCode::Right => {
                if let Some(d) = p.cur().filter(|e| e.dir).map(|e| e.path.clone()) { p.enter(d) }
            }
            KeyCode::Char('/') => p.filtering = true,
            KeyCode::Char(' ') => {
                if let Some(path) = p.cur().map(|e| e.path.clone()) {
                    if !p.selected.remove(&path) { p.selected.insert(path); }
                    p.step(1);
                }
            }
            KeyCode::Char(c) if !ctrl && c.is_alphanumeric() => p.jump_initial(c),
            KeyCode::Enter if shift => {
                if let Some(e) = p.cur() { return Ok(Some(vec![e.path.clone()])) }
            }
            KeyCode::Enter => {
                if !p.selected.is_empty() { return Ok(Some(p.selected.iter().cloned().collect())) }
                match p.cur() {
                    Some(e) if e.dir => { let d = e.path.clone(); p.enter(d) }
                    Some(e) => return Ok(Some(vec![e.path.clone()])),
                    None => {}
                }
            }
            _ => {}
        }
    }
}

fn draw_hist(f: &mut ratatui::Frame, p: &mut Picker, top: ratatui::layout::Rect, mid: ratatui::layout::Rect, bot: ratatui::layout::Rect) {
    f.render_widget(Paragraph::new(Line::from(vec![
        Span::styled(" \u{f1da} ", Style::new().fg(Color::Yellow)),
        Span::styled("History", Style::new().add_modifier(Modifier::BOLD)),
        Span::styled("  (1 = newest)", Style::new().fg(Color::DarkGray)),
    ])), top);
    let mut items: Vec<ListItem> = Vec::new();
    let mut cur = 0;
    for (i, set) in p.hist.iter().enumerate() {
        if i == p.hset && p.hfile.is_none() { cur = items.len() }
        let all = !set.is_empty() && set.iter().filter(|x| x.exists()).all(|x| p.selected.contains(x));
        let mark = if all { Span::styled("\u{f00c} ", Style::new().fg(Color::Green)) } else { Span::raw("  ") };
        items.push(ListItem::new(Line::from(vec![
            mark,
            Span::styled(format!("{} ", i + 1), Style::new().fg(Color::Yellow).add_modifier(Modifier::BOLD)),
            Span::styled(format!("({} file{})", set.len(), if set.len() == 1 { "" } else { "s" }), Style::new().fg(Color::DarkGray)),
        ])));
        for (j, path) in set.iter().enumerate() {
            if i == p.hset && p.hfile == Some(j) { cur = items.len() }
            let e = Entry { path: path.clone(), dir: path.is_dir(),
                name: path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default() };
            let (ic, col) = icon(&e);
            let gone = !path.exists();
            let sel = p.selected.contains(path);
            let mark = if sel { Span::styled("\u{f00c} ", Style::new().fg(Color::Green)) } else { Span::raw("  ") };
            let mut st = Style::new();
            if gone { st = st.fg(Color::DarkGray).add_modifier(Modifier::CROSSED_OUT) }
            else if sel { st = st.fg(Color::Green) } else if e.dir { st = st.fg(Color::Blue) }
            let parent = path.parent().map(|d| d.display().to_string()).unwrap_or_default();
            items.push(ListItem::new(Line::from(vec![
                Span::raw("    "), mark, Span::styled(format!("{ic} "), Style::new().fg(col)),
                Span::styled(if e.dir { format!("{}/", e.name) } else { e.name.clone() }, st),
                Span::styled(format!("  {parent}"), Style::new().fg(Color::DarkGray)),
            ])));
        }
    }
    if items.is_empty() { items.push(ListItem::new("   (history is empty)")) }
    p.hstate.select(Some(cur));
    f.render_stateful_widget(
        List::new(items).highlight_style(Style::new().bg(Color::Cyan).fg(Color::Black).add_modifier(Modifier::BOLD)),
        mid, &mut p.hstate);
    let level = if p.hfile.is_some() { "← Sets" } else { "→ Files" };
    f.render_widget(Paragraph::new(format!(
        " {} selected │ ↑/↓ Move  {level}  Space Mark  Enter Confirm  Tab Filer  Esc Close", p.selected.len()))
        .style(Style::new().fg(Color::DarkGray)), bot);
}
