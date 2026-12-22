//! Drop at mouse position: transparent layer-shell overlay + uinput press -> wl_data_device drag.
//! Hint mode: the same overlay first shows a letter grid; typed letters move the pointer there.
use std::{io::Write, thread::sleep, time::{Duration, Instant}};

use anyhow::{bail, Context, Result};
use evdev::{uinput::VirtualDevice, EventType, InputEvent, Key, RelativeAxisType};
use smithay_client_toolkit::{
    compositor::{CompositorHandler, CompositorState, Region},
    data_device_manager::{
        data_device::{DataDevice, DataDeviceHandler},
        data_offer::{DataOfferHandler, DragOffer},
        data_source::{DataSourceHandler, DragSource},
        DataDeviceManagerState, WritePipe,
    },
    delegate_compositor, delegate_data_device, delegate_layer, delegate_output, delegate_pointer,
    delegate_registry, delegate_seat, delegate_shm,
    output::{OutputHandler, OutputState},
    registry::{ProvidesRegistryState, RegistryState},
    registry_handlers,
    seat::{
        pointer::{PointerEvent, PointerEventKind, PointerHandler},
        Capability, SeatHandler, SeatState,
    },
    shell::{
        wlr_layer::{
            Anchor, KeyboardInteractivity, Layer, LayerShell, LayerShellHandler, LayerSurface,
            LayerSurfaceConfigure,
        },
        WaylandSurface,
    },
    shm::{slot::SlotPool, Shm, ShmHandler},
};
use wayland_client::{
    globals::registry_queue_init,
    protocol::{wl_data_device::WlDataDevice, wl_data_device_manager::DndAction, wl_data_source::WlDataSource,
        wl_output, wl_pointer, wl_seat, wl_shm, wl_surface},
    Connection, EventQueue, QueueHandle,
};

#[derive(PartialEq, Debug)]
enum Phase { WaitConfigure, Drawn, Entered, Dragging, Done(bool) }

struct Hint { rows: usize, cols: usize, first: Option<usize> }

struct App {
    registry: RegistryState,
    seat_state: SeatState,
    output_state: OutputState,
    compositor: CompositorState,
    shm: Shm,
    pool: SlotPool,
    layer: LayerSurface,
    ddm: DataDeviceManagerState,
    device: Option<DataDevice>,
    pointer: Option<wl_pointer::WlPointer>,
    source: Option<DragSource>,
    uri_list: String,
    phase: Phase,
    entered: bool,
    pos: (f64, f64),
    size: (u32, u32),
    hint: Option<Hint>,
    debug: bool,
}

/// Letters in label order (home row first). Matched by key position (evdev code).
const LETTERS: [(Key, u8); 26] = [
    (Key::KEY_A, b'A'), (Key::KEY_S, b'S'), (Key::KEY_D, b'D'), (Key::KEY_F, b'F'), (Key::KEY_G, b'G'),
    (Key::KEY_H, b'H'), (Key::KEY_J, b'J'), (Key::KEY_K, b'K'), (Key::KEY_L, b'L'), (Key::KEY_Q, b'Q'),
    (Key::KEY_W, b'W'), (Key::KEY_E, b'E'), (Key::KEY_R, b'R'), (Key::KEY_T, b'T'), (Key::KEY_Y, b'Y'),
    (Key::KEY_U, b'U'), (Key::KEY_I, b'I'), (Key::KEY_O, b'O'), (Key::KEY_P, b'P'), (Key::KEY_Z, b'Z'),
    (Key::KEY_X, b'X'), (Key::KEY_C, b'C'), (Key::KEY_V, b'V'), (Key::KEY_B, b'B'), (Key::KEY_N, b'N'),
    (Key::KEY_M, b'M'),
];

/// Wait (ms) after the post-grab pointer wiggle, before the release.
const DRAG_WAIT_MS: u64 = 800;

fn wiggle(d: &mut VirtualDevice) -> Result<()> {
    for dx in [1, -1] {
        d.emit(&[InputEvent::new(EventType::RELATIVE, RelativeAxisType::REL_X.0, dx)])?;
        sleep(Duration::from_millis(15));
    }
    Ok(())
}
fn button(d: &mut VirtualDevice, down: bool) -> Result<()> {
    d.emit(&[InputEvent::new(EventType::KEY, Key::BTN_LEFT.code(), down as i32)])?;
    Ok(())
}

/// Run roundtrips until predicate is true or timeout.
fn pump(q: &mut EventQueue<App>, app: &mut App, ms: u64, pred: &dyn Fn(&App) -> bool) -> Result<bool> {
    for _ in 0..(ms / 20).max(1) {
        q.roundtrip(app)?;
        if pred(app) { return Ok(true) }
        sleep(Duration::from_millis(20));
    }
    Ok(false)
}

/// Map the overlay and get pointer focus on it.
fn setup(uri_list: String, keyboard: bool, mouse: &mut VirtualDevice) -> Result<(App, EventQueue<App>)> {
    let conn = Connection::connect_to_env().context("no Wayland session")?;
    let (globals, mut queue) = registry_queue_init(&conn)?;
    let qh = queue.handle();
    let compositor = CompositorState::bind(&globals, &qh).context("wl_compositor")?;
    let layer_shell = LayerShell::bind(&globals, &qh).context("compositor lacks wlr-layer-shell")?;
    let shm = Shm::bind(&globals, &qh).context("wl_shm")?;
    let ddm = DataDeviceManagerState::bind(&globals, &qh).context("wl_data_device_manager")?;

    let surface = compositor.create_surface(&qh);
    let layer = layer_shell.create_layer_surface(&qh, surface, Layer::Overlay, Some("darui"), None);
    layer.set_anchor(Anchor::TOP | Anchor::BOTTOM | Anchor::LEFT | Anchor::RIGHT);
    layer.set_exclusive_zone(-1);
    layer.set_keyboard_interactivity(
        if keyboard { KeyboardInteractivity::Exclusive } else { KeyboardInteractivity::None });

    let mut app = App {
        registry: RegistryState::new(&globals),
        seat_state: SeatState::new(&globals, &qh),
        output_state: OutputState::new(&globals, &qh),
        compositor,
        pool: SlotPool::new(4, &shm)?,
        shm,
        layer,
        ddm,
        device: None,
        pointer: None,
        source: None,
        uri_list,
        phase: Phase::WaitConfigure,
        entered: false,
        pos: (0.0, 0.0),
        size: (1, 1),
        hint: None,
        debug: std::env::var_os("DARUI_DEBUG").is_some(),
    };

    // Bind pointer + data device BEFORE mapping the overlay; otherwise the compositor may
    // give pointer focus to the overlay before our wl_pointer exists, and never re-send Enter.
    if !pump(&mut queue, &mut app, 2000, &|a| a.device.is_some() && a.pointer.is_some())? { bail!("no pointer seat") }
    app.layer.commit();
    if !pump(&mut queue, &mut app, 2000, &|a| a.phase != Phase::WaitConfigure)? {
        bail!("overlay never appeared (phase {:?})", app.phase)
    }
    for _ in 0..5 {
        wiggle(mouse)?;
        if pump(&mut queue, &mut app, 200, &|a| a.entered)? { break }
    }
    if !app.entered { bail!("pointer never entered overlay") }
    Ok((app, queue))
}

/// Press, start the drag, release over the window beneath.
fn drag(mut app: App, mut queue: EventQueue<App>, mouse: &mut VirtualDevice) -> Result<()> {
    app.phase = Phase::Entered;
    button(mouse, true)?;
    if !pump(&mut queue, &mut app, 1000, &|a| a.phase == Phase::Dragging)? {
        button(mouse, false)?;
        bail!("press not received / drag not started")
    }
    // Let the target (and its GUI) see enter + motion before the drop.
    // Used by every mode (mouse / hint). Override with DARUI_DRAG_WAIT_MS.
    let wait = std::env::var("DARUI_DRAG_WAIT_MS").ok()
        .and_then(|v| v.parse::<u64>().ok()).unwrap_or(DRAG_WAIT_MS);
    if app.debug { eprintln!("[dbg] drag wait {wait} ms") }
    // The target GUI reacts only after motion, so wiggle right away, then wait.
    for _ in 0..3 { wiggle(mouse)?; pump(&mut queue, &mut app, 100, &|_| false)?; }
    pump(&mut queue, &mut app, wait, &|_| false)?;
    button(mouse, false)?;
    pump(&mut queue, &mut app, 5000, &|a| matches!(a.phase, Phase::Done(_)))?;
    match app.phase {
        Phase::Done(true) => Ok(()),
        Phase::Done(false) => bail!("drop cancelled: is the target window active? (or it refused the files)"),
        p => bail!("timeout waiting for drop result ({p:?})"),
    }
}

pub fn drop_at_mouse(uri_list: String, _n: usize, mouse: &mut VirtualDevice) -> Result<()> {
    let (app, queue) = setup(uri_list, false, mouse)?;
    drag(app, queue, mouse)
}

pub fn drop_at_hint(uri_list: String, mouse: &mut VirtualDevice) -> Result<()> {
    let (mut app, mut queue) = setup(uri_list, true, mouse)?;
    let (w, h) = app.size;
    app.hint = Some(Hint {
        cols: (w as usize / 73).clamp(1, 26),
        rows: (h as usize / 60).clamp(1, 26),
        first: None,
    });
    app.draw();

    // Read physical keyboards directly (key positions; no xkb needed).
    let mut kbds: Vec<evdev::Device> = evdev::enumerate().map(|(_, d)| d)
        .filter(|d| d.name() != Some("darui virtual input"))
        .filter(|d| d.supported_keys().map_or(false, |k| k.contains(Key::KEY_A)))
        .collect();
    let held = |kbds: &mut Vec<evdev::Device>| -> Vec<Key> {
        // One keyboard often has several evdev nodes reporting the same key -> dedup.
        let mut v: Vec<Key> = kbds.iter_mut().filter_map(|d| d.get_key_state().ok())
            .flat_map(|s| s.iter().collect::<Vec<_>>()).collect();
        v.sort_by_key(|k| k.code());
        v.dedup();
        v
    };
    let mut prev = held(&mut kbds);
    let start = Instant::now();
    let target = loop {
        if start.elapsed() > Duration::from_secs(30) { bail!("hint: timed out") }
        pump(&mut queue, &mut app, 20, &|_| false)?;
        let now = held(&mut kbds);
        let fresh: Vec<Key> = now.iter().filter(|k| !prev.contains(k)).copied().collect();
        prev = now;
        let mut chosen = None;
        for k in fresh {
            let hint = app.hint.as_mut().unwrap();
            if k == Key::KEY_ESC { bail!("hint: cancelled") }
            if k == Key::KEY_BACKSPACE { hint.first = None; app.draw(); continue }
            let Some(i) = LETTERS.iter().position(|(lk, _)| *lk == k) else { continue };
            match hint.first {
                None if i < hint.rows => { hint.first = Some(i); app.draw() }
                Some(r) if i < hint.cols => {
                    let (cw, ch) = (w as f64 / hint.cols as f64, h as f64 / hint.rows as f64);
                    chosen = Some(((i as f64 + 0.5) * cw, (r as f64 + 0.5) * ch));
                }
                _ => {}
            }
        }
        if let Some(t) = chosen { break t }
    };

    // Hide the grid, give keyboard focus back.
    app.hint = None;
    app.layer.set_keyboard_interactivity(KeyboardInteractivity::None);
    app.draw();

    // Closed-loop move: pointer acceleration makes relative moves inexact, so correct
    // using the position the overlay reports.
    let close = |a: &App| (target.0 - a.pos.0).abs() < 3.0 && (target.1 - a.pos.1).abs() < 3.0;
    for _ in 0..80 {
        if close(&app) { break }
        let (dx, dy) = (target.0 - app.pos.0, target.1 - app.pos.1);
        let step = |d: f64| -> i32 {
            let s = d.round().clamp(-3000.0, 3000.0) as i32;
            if s == 0 { d.signum() as i32 } else { s }
        };
        let before = app.pos;
        mouse.emit(&[
            InputEvent::new(EventType::RELATIVE, RelativeAxisType::REL_X.0, step(dx)),
            InputEvent::new(EventType::RELATIVE, RelativeAxisType::REL_Y.0, step(dy)),
        ])?;
        // wait only until the overlay reports the new position
        pump(&mut queue, &mut app, 100, &|a| a.pos != before)?;
    }
    if app.debug { eprintln!("[dbg] target {target:?} reached {:?}", app.pos) }
    if !close(&app) { bail!("hint: pointer did not reach the target ({:?} vs {target:?})", app.pos) }
    // give follow_mouse a moment to focus the window under the pointer
    pump(&mut queue, &mut app, 80, &|_| false)?;
    crate::input::wait_keys_released();
    drag(app, queue, mouse)
}

impl App {
    fn draw(&mut self) {
        let (w, h) = (self.size.0.max(1) as i32, self.size.1.max(1) as i32);
        if self.pool.len() < (w * h * 4) as usize { self.pool.resize((w * h * 4) as usize).unwrap(); }
        let (buf, canvas) = self.pool.create_buffer(w, h, w * 4, wl_shm::Format::Argb8888).unwrap();
        canvas.fill(0); // fully transparent
        if let Some(hint) = &self.hint { draw_hints(canvas, w as usize, h as usize, hint) }
        let s = self.layer.wl_surface();
        s.damage_buffer(0, 0, w, h);
        buf.attach_to(s).unwrap();
        self.layer.commit();
    }
}

// ---- hint rendering (premultiplied ARGB) ----
const SHADE: u32 = 0x00000000;
const LINE: u32 = 0x28282828;
const BOX: u32 = 0xA0101010;
const YELLOW: u32 = 0xFFFFD040;
const GREEN: u32 = 0xFF50E070;
const SCALE: usize = 2;

fn px(c: &mut [u8], w: usize, h: usize, x: usize, y: usize, v: u32) {
    if x < w && y < h { c[(y * w + x) * 4..][..4].copy_from_slice(&v.to_le_bytes()) }
}
fn rect(c: &mut [u8], w: usize, h: usize, x: usize, y: usize, rw: usize, rh: usize, v: u32) {
    for yy in y..(y + rh).min(h) { for xx in x..(x + rw).min(w) { px(c, w, h, xx, yy, v) } }
}
fn glyph(c: &mut [u8], w: usize, h: usize, x: usize, y: usize, ch: u8, v: u32) {
    let g = FONT[(ch - b'A') as usize];
    for (row, bits) in g.iter().enumerate() {
        for col in 0..5 {
            if bits & (0b10000 >> col) != 0 { rect(c, w, h, x + col * SCALE, y + row * SCALE, SCALE, SCALE, v) }
        }
    }
}
fn draw_hints(c: &mut [u8], w: usize, h: usize, hint: &Hint) {
    for p in c.chunks_exact_mut(4) { p.copy_from_slice(&SHADE.to_le_bytes()) }
    let (cw, ch) = (w as f64 / hint.cols as f64, h as f64 / hint.rows as f64);
    for i in 1..hint.cols { rect(c, w, h, (i as f64 * cw) as usize, 0, 1, h, LINE) }
    for i in 1..hint.rows { rect(c, w, h, 0, (i as f64 * ch) as usize, w, 1, LINE) }
    let (gw, gh) = (5 * SCALE, 7 * SCALE);
    let (bw, bh) = (2 * gw + SCALE + 6, gh + 6);
    for r in 0..hint.rows {
        if hint.first.is_some_and(|f| f != r) { continue }
        for col in 0..hint.cols {
            let cx = ((col as f64 + 0.5) * cw) as usize;
            let cy = ((r as f64 + 0.5) * ch) as usize;
            let (x, y) = (cx.saturating_sub(bw / 2), cy.saturating_sub(bh / 2));
            rect(c, w, h, x, y, bw, bh, BOX);
            let first_col = if hint.first.is_some() { GREEN } else { YELLOW };
            glyph(c, w, h, x + 3, y + 3, LETTERS[r].1, first_col);
            glyph(c, w, h, x + 3 + gw + SCALE, y + 3, LETTERS[col].1, YELLOW);
        }
    }
}

/// 5x7 bitmap font, A-Z.
const FONT: [[u8; 7]; 26] = [
    [0b01110, 0b10001, 0b10001, 0b11111, 0b10001, 0b10001, 0b10001], // A
    [0b11110, 0b10001, 0b10001, 0b11110, 0b10001, 0b10001, 0b11110], // B
    [0b01110, 0b10001, 0b10000, 0b10000, 0b10000, 0b10001, 0b01110], // C
    [0b11110, 0b10001, 0b10001, 0b10001, 0b10001, 0b10001, 0b11110], // D
    [0b11111, 0b10000, 0b10000, 0b11110, 0b10000, 0b10000, 0b11111], // E
    [0b11111, 0b10000, 0b10000, 0b11110, 0b10000, 0b10000, 0b10000], // F
    [0b01110, 0b10001, 0b10000, 0b10111, 0b10001, 0b10001, 0b01111], // G
    [0b10001, 0b10001, 0b10001, 0b11111, 0b10001, 0b10001, 0b10001], // H
    [0b01110, 0b00100, 0b00100, 0b00100, 0b00100, 0b00100, 0b01110], // I
    [0b00111, 0b00010, 0b00010, 0b00010, 0b00010, 0b10010, 0b01100], // J
    [0b10001, 0b10010, 0b10100, 0b11000, 0b10100, 0b10010, 0b10001], // K
    [0b10000, 0b10000, 0b10000, 0b10000, 0b10000, 0b10000, 0b11111], // L
    [0b10001, 0b11011, 0b10101, 0b10101, 0b10001, 0b10001, 0b10001], // M
    [0b10001, 0b10001, 0b11001, 0b10101, 0b10011, 0b10001, 0b10001], // N
    [0b01110, 0b10001, 0b10001, 0b10001, 0b10001, 0b10001, 0b01110], // O
    [0b11110, 0b10001, 0b10001, 0b11110, 0b10000, 0b10000, 0b10000], // P
    [0b01110, 0b10001, 0b10001, 0b10001, 0b10101, 0b10010, 0b01101], // Q
    [0b11110, 0b10001, 0b10001, 0b11110, 0b10100, 0b10010, 0b10001], // R
    [0b01111, 0b10000, 0b10000, 0b01110, 0b00001, 0b00001, 0b11110], // S
    [0b11111, 0b00100, 0b00100, 0b00100, 0b00100, 0b00100, 0b00100], // T
    [0b10001, 0b10001, 0b10001, 0b10001, 0b10001, 0b10001, 0b01110], // U
    [0b10001, 0b10001, 0b10001, 0b10001, 0b10001, 0b01010, 0b00100], // V
    [0b10001, 0b10001, 0b10001, 0b10101, 0b10101, 0b10101, 0b01010], // W
    [0b10001, 0b10001, 0b01010, 0b00100, 0b01010, 0b10001, 0b10001], // X
    [0b10001, 0b10001, 0b01010, 0b00100, 0b00100, 0b00100, 0b00100], // Y
    [0b11111, 0b00001, 0b00010, 0b00100, 0b01000, 0b10000, 0b11111], // Z
];

impl PointerHandler for App {
    fn pointer_frame(&mut self, _: &Connection, qh: &QueueHandle<Self>, _: &wl_pointer::WlPointer, evs: &[PointerEvent]) {
        for e in evs {
            let ours = &e.surface == self.layer.wl_surface();
            if self.debug { eprintln!("[dbg] pointer {:?} ours={ours} phase={:?}", e.kind, self.phase) }
            if !ours { continue }
            match e.kind {
                PointerEventKind::Enter { .. } | PointerEventKind::Motion { .. } => {
                    self.entered = true;
                    self.pos = e.position;
                }
                PointerEventKind::Press { serial, .. } if self.phase == Phase::Entered => {
                    let src = self.ddm.create_drag_and_drop_source(
                        qh, ["text/uri-list"], DndAction::Copy);
                    src.start_drag(self.device.as_ref().unwrap(), self.layer.wl_surface(), None, serial);
                    self.source = Some(src);
                    // Make the overlay click-through so the drop hits the window beneath.
                    let r = Region::new(&self.compositor).unwrap();
                    self.layer.wl_surface().set_input_region(Some(r.wl_region()));
                    self.layer.commit();
                    self.phase = Phase::Dragging;
                }
                _ => {}
            }
        }
    }
}

impl DataSourceHandler for App {
    fn accept_mime(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &WlDataSource, _: Option<String>) {}
    fn send_request(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &WlDataSource, _mime: String, mut fd: WritePipe) {
        let _ = fd.write_all(self.uri_list.as_bytes());
    }
    fn cancelled(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &WlDataSource) { self.phase = Phase::Done(false) }
    fn dnd_dropped(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &WlDataSource) {}
    fn dnd_finished(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &WlDataSource) { self.phase = Phase::Done(true) }
    fn action(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &WlDataSource, _: DndAction) {}
}

impl DataDeviceHandler for App {
    fn enter(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &WlDataDevice, _: f64, _: f64, _: &wl_surface::WlSurface) {}
    fn leave(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &WlDataDevice) {}
    fn motion(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &WlDataDevice, _: f64, _: f64) {}
    fn selection(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &WlDataDevice) {}
    fn drop_performed(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &WlDataDevice) {}
}
impl DataOfferHandler for App {
    fn source_actions(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &mut DragOffer, _: DndAction) {}
    fn selected_action(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &mut DragOffer, _: DndAction) {}
}

impl LayerShellHandler for App {
    fn closed(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &LayerSurface) { self.phase = Phase::Done(false) }
    fn configure(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &LayerSurface, c: LayerSurfaceConfigure, _: u32) {
        if self.phase == Phase::WaitConfigure {
            self.size = c.new_size;
            self.draw();
            self.phase = Phase::Drawn;
        }
    }
}

impl SeatHandler for App {
    fn seat_state(&mut self) -> &mut SeatState { &mut self.seat_state }
    fn new_seat(&mut self, _: &Connection, qh: &QueueHandle<Self>, seat: wl_seat::WlSeat) {
        if self.device.is_none() { self.device = Some(self.ddm.get_data_device(qh, &seat)) }
    }
    fn new_capability(&mut self, _: &Connection, qh: &QueueHandle<Self>, seat: wl_seat::WlSeat, cap: Capability) {
        if self.device.is_none() { self.device = Some(self.ddm.get_data_device(qh, &seat)) }
        if cap == Capability::Pointer && self.pointer.is_none() {
            self.pointer = self.seat_state.get_pointer(qh, &seat).ok();
        }
    }
    fn remove_capability(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_seat::WlSeat, _: Capability) {}
    fn remove_seat(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_seat::WlSeat) {}
}

impl CompositorHandler for App {
    fn scale_factor_changed(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_surface::WlSurface, _: i32) {}
    fn transform_changed(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_surface::WlSurface, _: wl_output::Transform) {}
    fn frame(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_surface::WlSurface, _: u32) {}
    fn surface_enter(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_surface::WlSurface, _: &wl_output::WlOutput) {}
    fn surface_leave(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_surface::WlSurface, _: &wl_output::WlOutput) {}
}
impl OutputHandler for App {
    fn output_state(&mut self) -> &mut OutputState { &mut self.output_state }
    fn new_output(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_output::WlOutput) {}
    fn update_output(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_output::WlOutput) {}
    fn output_destroyed(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_output::WlOutput) {}
}
impl ShmHandler for App { fn shm_state(&mut self) -> &mut Shm { &mut self.shm } }
impl ProvidesRegistryState for App {
    fn registry(&mut self) -> &mut RegistryState { &mut self.registry }
    registry_handlers![OutputState, SeatState];
}

delegate_compositor!(App);
delegate_output!(App);
delegate_shm!(App);
delegate_seat!(App);
delegate_pointer!(App);
delegate_layer!(App);
delegate_data_device!(App);
delegate_registry!(App);
