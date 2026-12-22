# darui

**Keyboard-only drag & drop for Linux (Wayland).**

![darui: pick files and drop them into a browser input without the mouse](docs/demo.gif)

You are typing in a browser, a chat app or an AI assistant and want to attach a file. Press one key: a small terminal file picker opens, you choose the files, and they are dropped into the input you were typing in. No file dialog, no mouse, no dragging.

```fish
darui pick --drop      # bind this to a key (see Hyprland example)
```

Or stage files from a terminal / file manager first and drop them later:

```fish
darui add ~/Pictures/shot.png      # stage a file
darui drop                         # drop it into the focused input
```

Works with Hyprland, Sway and other wlroots compositors, any terminal (e.g. foot), and file managers like Yazi.

## Use cases

- Upload screenshots or photos to a website from the terminal.
- Attach files or images to an AI chat (ChatGPT, Claude, Gemini) or a messenger.
- Collect files across several folders, then send them in one go.
- Send a clipboard screenshot as a file (`darui add --clip`).
- Shrink, recompress, strip EXIF from or zip files on the way out, leaving the originals untouched.

## Features

- **Stage, then drop** — collect files with `add` or the built-in picker, drop them with one key.
- **Three drop modes**
  - `text` (default): pastes the files into the focused input (Ctrl+V with a `text/uri-list` clipboard). Your previous clipboard text is restored afterwards.
  - `mouse`: real drag & drop onto the window under the pointer.
  - `hint`: a letter grid over the screen; type two letters and darui moves the pointer there and drops.
- **Built-in TUI picker** (`darui pick`) with Nerd Font icons, multi-select, filter, and a **history screen** (`Tab`).
- **History** — the last few dropped sets are kept; re-drop or re-stage them any time.
- **Clipboard images** — `darui add --clip` saves a screenshot on the clipboard (e.g. from grim) as a PNG and stages it.
- **On-the-fly transforms** (originals are never touched): zip everything, resize / recompress images, strip EXIF, rename with a template.
- **No daemon** — state is a small JSON file.

## Requirements

- A Wayland compositor with **wlr-layer-shell** (Hyprland, Sway, river, …) — needed for `--at mouse` and `--at hint`
- **wl-clipboard** (`wl-copy`, `wl-paste`)
- Access to **/dev/uinput** — add yourself to the `input` group (log out and back in):
  ```sh
  sudo usermod -aG input $USER
  ```
- `setsid` (util-linux) for `pick --drop`
- Optional: `notify-send` for `--notify`, a **Nerd Font** in your terminal for picker icons

## Install

Prebuilt binary (x86_64): download `darui-x86_64-linux` from [Releases](https://github.com/m0nuke/darui-keyboard-drag-drop/releases), then:

```sh
install -m 755 darui-x86_64-linux ~/.local/bin/darui
```

From source:

```sh
git clone https://github.com/m0nuke/darui-keyboard-drag-drop
cd darui-keyboard-drag-drop
cargo build --release
cp target/release/darui ~/.local/bin/
```

## Usage

```
darui add [--append] [--all] [--include-git] <path>...   stage files/dirs
darui add --clip [--append]                              stage the clipboard image
darui add --history N [--append]                         put saved set N back on the stage
darui pick [--append] [--history [N]] [dir]              TUI picker; stages the choice
           [--drop [drop options]]                       …and drop right after picking
darui list                                               show the stage and history
darui clear [--history [N]]                              empty the stage / delete saved sets
darui drop [--at text|mouse|hint] [--zip] [--history N]  drop the stage
           [--resize PX] [--quality Q] [--strip] [--rename TPL]
```

- `add`, `add --clip` and `pick` **replace** the stage; `--append` adds to it.
- `drop` with an empty stage re-drops the last set.
- `--all`: for a directory, stage every file inside (`.git`, `.gitignore`… skipped unless `--include-git`).
- `--rename` variables: `{name} {ext} {date} {time} {n}` — e.g. `--rename {date}_{name}`.
- `clear --history` deletes all saved sets; `clear --history N` deletes only set N.
- `--notify` works with any command.
- `pick` exits with code 2 when cancelled, so `darui pick && darui drop` skips the drop.

### Short options

Can be combined, e.g. `-az`, `-Hd`:

| | | | |
|---|---|---|---|
| `-a` `--append` | `-A` `--all` | `-c` `--clip` | `-d` `--drop` |
| `-H` `--history` | `-n` `--notify` | `-t` `--at` | `-z` `--zip` |
| `-s` `--strip` | `-r` `--rename` | `-R` `--resize` | `-q` `--quality` |

### Picker keys

| Key | Filer | History screen |
|---|---|---|
| ↑ / ↓ | move | move |
| ← / → | parent / enter dir | back to sets / into a set's files |
| Space | mark | mark (whole set, or one file) |
| Enter | confirm | confirm |
| Shift+Enter | stage item under cursor | |
| Tab | → history | → filer |
| letter | jump to initial | |
| `/` | filter | |
| Ctrl+A / Ctrl+H | mark all / hidden files | |
| Esc | clear filter / quit | quit |

Files that no longer exist are shown crossed out in the history and skipped.

## Hyprland example

With `follow_mouse = 1`, the picker window must float; otherwise focus does not return to the window you came from.

```lua
-- pick files and drop them into the window you came from
hl.bind(mainMod .. " + D", hl.dsp.exec_cmd(terminal .. " --app-id=floating darui pick --drop"))

hl.window_rule({
    name = "foot-float",
    match = { class = "floating" },
    float = true,
    size = { 700, 900 },
})
```

`terminal` is `"foot"` here. For the history screen, use `darui pick -Hd`.

## Yazi

`~/.config/yazi/keymap.toml`, inside `[mgr] prepend_keymap = [ … ]`:

```toml
{ on = ["c", "d"], run = 'shell -- darui add %s', desc = "darui: stage selected" },
{ on = ["c", "a"], run = 'shell -- darui add --append %s', desc = "darui: add to stage" },
```

## Configuration

`~/.config/darui/config.toml` (all optional):

```toml
history_limit = 3         # saved sets to keep
notify = false            # desktop notifications
include_git = false       # include .git etc. with --all / --zip
restore_clipboard = true  # after --at text, put your previous text back
```

Environment variables:

- `DARUI_DRAG_WAIT_MS` — wait before releasing a drag (default 800). Raise it if a target app misses drops.
- `DARUI_DEBUG` — print drag debug output.

State lives in `~/.local/state/darui/` (`state.json`, `clips/` — the 20 newest clipboard images are kept).

## How it compares

| | darui | ripdrag / blobdrop | GUI file manager |
|---|---|---|---|
| Works without the mouse | yes | no (you drag the item) | mostly no |
| Stage files first, drop later | yes | no | no |
| Built-in TUI picker + history | yes | no | — |
| Transform files before sending | yes | no | no |

ripdrag and blobdrop open a small window you drag files out of with the mouse; darui stages files and moves the pointer and drops for you.

## Drop modes in detail

- `--at text` is **not** a real drag: it puts the files on the clipboard as `text/uri-list` and presses Ctrl+V. It works in browsers and most chat apps; apps that don't accept pasted files need `mouse` or `hint`.
- `--at mouse` and `--at hint` do a **real Wayland drag & drop** (wl_data_device), so they work wherever dropping with the mouse works.

## Permissions (/dev/uinput)

darui presses keys (Ctrl+V) and moves or clicks the pointer through a virtual input device in `/dev/uinput`, and `--at hint` reads key presses from `/dev/input`. Both need membership in the `input` group. That group can read all keyboard input, so only add yourself if you are comfortable with that. darui itself sends no data anywhere and runs only when you call it (no daemon).

## Limitations

- Wayland only (no X11); `mouse` / `hint` need a compositor with wlr-layer-shell (not GNOME).
- `mouse` / `hint`: the target window must be active.
- Image transforms support png / jpg / webp.

## Notes

- `pick --drop` writes the drop's output to `/tmp/darui-drop.log`.
- Clipboard writes use `--sensitive`, so history managers like cliphist skip them.

## License

MIT — see [LICENSE](LICENSE).
