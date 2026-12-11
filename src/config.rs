//! Config file loading (%APPDATA%\rust_zoomit\config.toml) and hotkey string parsing.

use serde::Deserialize;
use std::path::PathBuf;
use windows::Win32::UI::Input::KeyboardAndMouse::*;

pub const DEFAULT_CONFIG: &str = include_str!("../config.example.toml");

#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct Config {
    pub hotkeys: Hotkeys,
    pub zoom: Zoom,
    pub lens: Lens,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct Hotkeys {
    pub toggle_lens: String,
    pub toggle_fullscreen: String,
    pub zoom_in: String,
    pub zoom_out: String,
    pub wheel_modifier: String,
    pub close: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct Zoom {
    pub default: f32,
    pub min: f32,
    pub max: f32,
    pub step: f32,
    pub smooth: bool,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct Lens {
    pub size: u32,
    pub shape: String,
    pub filter: String,
}

impl Default for Config {
    fn default() -> Self {
        Self { hotkeys: Hotkeys::default(), zoom: Zoom::default(), lens: Lens::default() }
    }
}

impl Default for Hotkeys {
    fn default() -> Self {
        Self {
            toggle_lens: "Ctrl+Alt+1".into(),
            toggle_fullscreen: "Ctrl+Alt+2".into(),
            zoom_in: "Ctrl+Alt+Up".into(),
            zoom_out: "Ctrl+Alt+Down".into(),
            wheel_modifier: "".into(),
            close: "Esc".into(),
        }
    }
}

impl Default for Zoom {
    fn default() -> Self {
        Self { default: 2.0, min: 1.25, max: 8.0, step: 0.25, smooth: true }
    }
}

impl Default for Lens {
    fn default() -> Self {
        Self { size: 360, shape: "circle".into(), filter: "linear".into() }
    }
}

impl Config {
    pub fn sanitize(mut self) -> Self {
        let z = &mut self.zoom;
        if !(z.min >= 1.0) { z.min = 1.0; }
        if !(z.max > z.min) { z.max = z.min.max(8.0); }
        if !(z.step > 0.0) { z.step = 0.25; }
        z.default = z.default.clamp(z.min, z.max);
        self.lens.size = self.lens.size.clamp(64, 2000);
        self
    }

    pub fn is_circle(&self) -> bool {
        !self.lens.shape.eq_ignore_ascii_case("rect")
    }

    pub fn nearest_filter(&self) -> bool {
        self.lens.filter.eq_ignore_ascii_case("nearest")
    }
}

pub fn config_path() -> PathBuf {
    let base = std::env::var_os("APPDATA").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("."));
    base.join("rust_zoomit").join("config.toml")
}

/// Loads the config, writing the default file first if none exists.
/// Returns the config plus an error message if the file could not be parsed.
pub fn load() -> (Config, Option<String>) {
    let path = config_path();
    if !path.exists() {
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let _ = std::fs::write(&path, DEFAULT_CONFIG);
    }
    match std::fs::read_to_string(&path) {
        Ok(text) => match toml::from_str::<Config>(&text) {
            Ok(c) => (c.sanitize(), None),
            Err(e) => (Config::default(), Some(format!("設定檔格式錯誤，改用預設值：\n{e}"))),
        },
        Err(_) => (Config::default(), None),
    }
}

/// A parsed hotkey: modifier flags plus an optional virtual key.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KeyCombo {
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
    pub win: bool,
    pub vk: Option<u32>,
}

impl KeyCombo {
    pub fn modifiers(&self) -> HOT_KEY_MODIFIERS {
        let mut m = HOT_KEY_MODIFIERS(0);
        if self.ctrl { m |= MOD_CONTROL; }
        if self.alt { m |= MOD_ALT; }
        if self.shift { m |= MOD_SHIFT; }
        if self.win { m |= MOD_WIN; }
        m
    }
}

/// Parses strings such as "Ctrl+Alt+Z", "Win+Shift+F5", "Esc" or (modifiers only) "Ctrl+Alt".
pub fn parse_combo(s: &str) -> Result<KeyCombo, String> {
    let mut c = KeyCombo { ctrl: false, alt: false, shift: false, win: false, vk: None };
    let s = s.trim();
    if s.is_empty() {
        return Err("空白".into());
    }
    for part in s.split('+').map(str::trim) {
        let lower = part.to_ascii_lowercase();
        match lower.as_str() {
            "ctrl" | "control" => c.ctrl = true,
            "alt" => c.alt = true,
            "shift" => c.shift = true,
            "win" | "windows" | "super" => c.win = true,
            "" => return Err(format!("無法解析「{s}」")),
            _ => {
                if c.vk.is_some() {
                    return Err(format!("「{s}」包含一個以上的按鍵"));
                }
                c.vk = Some(key_name_to_vk(&lower).ok_or_else(|| format!("不認得的按鍵「{part}」"))?);
            }
        }
    }
    Ok(c)
}

fn key_name_to_vk(k: &str) -> Option<u32> {
    let b = k.as_bytes();
    if b.len() == 1 {
        let ch = b[0].to_ascii_uppercase();
        if ch.is_ascii_uppercase() || ch.is_ascii_digit() {
            return Some(ch as u32);
        }
    }
    if let Some(n) = k.strip_prefix('f').and_then(|n| n.parse::<u32>().ok()) {
        if (1..=24).contains(&n) {
            return Some(VK_F1.0 as u32 + n - 1);
        }
    }
    if let Some(n) = k.strip_prefix("num").and_then(|n| n.parse::<u32>().ok()) {
        if n <= 9 {
            return Some(VK_NUMPAD0.0 as u32 + n);
        }
    }
    let vk = match k {
        "up" => VK_UP,
        "down" => VK_DOWN,
        "left" => VK_LEFT,
        "right" => VK_RIGHT,
        "esc" | "escape" => VK_ESCAPE,
        "space" => VK_SPACE,
        "enter" | "return" => VK_RETURN,
        "tab" => VK_TAB,
        "backspace" => VK_BACK,
        "pageup" | "pgup" => VK_PRIOR,
        "pagedown" | "pgdn" => VK_NEXT,
        "home" => VK_HOME,
        "end" => VK_END,
        "insert" | "ins" => VK_INSERT,
        "delete" | "del" => VK_DELETE,
        "plus" | "=" => VK_OEM_PLUS,
        "minus" | "-" => VK_OEM_MINUS,
        "numplus" | "add" => VK_ADD,
        "numminus" | "subtract" => VK_SUBTRACT,
        "pause" => VK_PAUSE,
        "printscreen" | "prtsc" => VK_SNAPSHOT,
        "scrolllock" => VK_SCROLL,
        "`" | "backtick" => VK_OEM_3,
        _ => return None,
    };
    Some(vk.0 as u32)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_combos() {
        let c = parse_combo("Ctrl+Alt+Z").unwrap();
        assert!(c.ctrl && c.alt && !c.shift && c.vk == Some('Z' as u32));
        assert_eq!(parse_combo("esc").unwrap().vk, Some(VK_ESCAPE.0 as u32));
        assert_eq!(parse_combo("Win+F5").unwrap().vk, Some(VK_F5.0 as u32));
        let m = parse_combo("Ctrl+Alt").unwrap();
        assert!(m.vk.is_none());
        assert!(parse_combo("Ctrl+Foo").is_err());
        assert!(parse_combo("A+B").is_err());
    }

    #[test]
    fn default_file_parses() {
        let c: Config = toml::from_str(DEFAULT_CONFIG).unwrap();
        assert_eq!(c.hotkeys.toggle_lens, "Ctrl+Alt+1");
        assert_eq!(c.lens.size, 360);
    }
}
