//! Virtual input via /dev/uinput (kernel level -> works on any compositor).
use std::{thread::sleep, time::{Duration, Instant}};

use anyhow::{Context, Result};
use evdev::{
    uinput::{VirtualDevice, VirtualDeviceBuilder},
    AttributeSet, EventType, InputEvent, Key, RelativeAxisType,
};

const NAME: &str = "darui virtual input";

pub fn device() -> Result<VirtualDevice> {
    let mut keys = AttributeSet::<Key>::new();
    for k in [Key::BTN_LEFT, Key::BTN_RIGHT, Key::KEY_LEFTCTRL, Key::KEY_C, Key::KEY_V] {
        keys.insert(k);
    }
    let mut rel = AttributeSet::<RelativeAxisType>::new();
    rel.insert(RelativeAxisType::REL_X);
    rel.insert(RelativeAxisType::REL_Y);
    let d = VirtualDeviceBuilder::new()
        .context("cannot open /dev/uinput (are you in the 'input' group?)")?
        .name(NAME)
        .with_keys(&keys)?
        .with_relative_axes(&rel)?
        .build()?;
    // The compositor needs a moment to pick up a new device.
    sleep(Duration::from_millis(250));
    Ok(d)
}

/// Press Ctrl+<key> (key = KEY_C / KEY_V).
pub fn ctrl(d: &mut VirtualDevice, key: Key) -> Result<()> {
    let k = |c: Key, v| InputEvent::new(EventType::KEY, c.code(), v);
    d.emit(&[k(Key::KEY_LEFTCTRL, 1)])?;
    sleep(Duration::from_millis(15));
    d.emit(&[k(key, 1)])?;
    sleep(Duration::from_millis(15));
    d.emit(&[k(key, 0)])?;
    sleep(Duration::from_millis(15));
    d.emit(&[k(Key::KEY_LEFTCTRL, 0)])?;
    Ok(())
}

/// Wait until the user has released every physical key/button (e.g. the hotkey's
/// Super), so it doesn't combine with our synthetic Ctrl+V or turn our drag into
/// a compositor "move window" drag. Gives up silently after 2 s.
pub fn wait_keys_released() {
    let start = Instant::now();
    let mut devs: Vec<_> = evdev::enumerate()
        .map(|(_, d)| d)
        .filter(|d| d.name() != Some(NAME))
        .filter(|d| d.supported_keys().map_or(false, |k| k.contains(Key::KEY_A) || k.contains(Key::BTN_LEFT)))
        .collect();
    while start.elapsed() < Duration::from_secs(2) {
        let any = devs.iter_mut().any(|d| d.get_key_state().map_or(false, |s| s.iter().next().is_some()));
        if !any { return }
        sleep(Duration::from_millis(20));
    }
}
