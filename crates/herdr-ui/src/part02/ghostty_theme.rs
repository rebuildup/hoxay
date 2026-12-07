//! Ghostty theme resolution — port of `server/part01/ghostty.ts` (issue #35
//! upstream, #807 here).
//!
//! Reads Ghostty's effective color configuration — config file,
//! `theme =` (including `dark:...,light:...` variants), custom theme
//! files and built-in themes shipped inside Ghostty.app — and reduces
//! it to the palette the host needs. Read-only: hoxay never writes
//! Ghostty configuration.
//!
//! Resolution order mirrors Ghostty: theme colors are the base, then
//! explicit keys in the user config (`background`, `foreground`,
//! `palette`, cursor and selection colors) override them.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

use gpui::Hsla;
use terminal_view::style::parse_color;
use ui_kit::tokens::Palette;

/// `background-image-position` vocabulary (`GhosttyBackgroundImagePosition`).
pub const IMAGE_POSITIONS: [&str; 9] = [
    "top-left",
    "top-center",
    "top-right",
    "center-left",
    "center",
    "center-right",
    "bottom-left",
    "bottom-center",
    "bottom-right",
];
/// `background-image-fit` vocabulary (`GhosttyBackgroundImageFit`).
pub const IMAGE_FITS: [&str; 4] = ["contain", "cover", "stretch", "none"];
/// Ghostty supports no other background image formats.
const IMAGE_EXTENSIONS: [&str; 3] = ["png", "jpg", "jpeg"];
/// `ghosttyImageDataUrl`'s cap — the largest background image the host
/// will decode into the renderer.
pub const MAX_IMAGE_BYTES: u64 = 64 * 1024 * 1024;

/// `GhosttyBackgroundImage` — the `background-image` family.
#[derive(Debug, Clone, PartialEq)]
pub struct GhosttyBackgroundImage {
    /// absolute path to a PNG or JPEG file
    pub path: String,
    /// `background-image-opacity`: relative to `background-opacity`,
    /// may exceed 1. `None` = the Ghostty default (1).
    pub opacity: Option<f64>,
    /// `background-image-position`; `None` = `center`.
    pub position: Option<String>,
    /// `background-image-fit`; `None` = `contain`.
    pub fit: Option<String>,
    /// `background-image-repeat`; `None` = false.
    pub repeat: Option<bool>,
}

/// `GhosttyPalette.mode`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GhosttyMode {
    Dark,
    Light,
}

/// `GhosttyPalette` — the resolved effective palette.
#[derive(Debug, Clone, PartialEq)]
pub struct GhosttyPalette {
    pub background: Option<String>,
    pub foreground: Option<String>,
    /// ANSI 0-15 as `#rrggbb`, sparse.
    pub palette: [Option<String>; 16],
    pub cursor_color: Option<String>,
    /// `cursor-text` — a CSS colour or the `cell-foreground`/
    /// `cell-background` keywords (issue #382 upstream).
    pub cursor_text: Option<String>,
    pub selection_background: Option<String>,
    pub selection_foreground: Option<String>,
    /// `background-opacity`: window background alpha, 0..=1 (default 1).
    pub background_opacity: Option<f64>,
    /// `background-image` family.
    pub background_image: Option<GhosttyBackgroundImage>,
    pub theme_name: Option<String>,
    pub mode: GhosttyMode,
}

/// One parsed `key = value` line. `dir` is the directory of the file
/// the entry was read from — relative paths (e.g. `background-image`)
/// resolve against it.
#[derive(Debug, Clone)]
pub struct ConfigEntry {
    pub key: String,
    pub value: String,
    pub dir: Option<PathBuf>,
}

const COLOR_KEYS: [&str; 8] = [
    "background",
    "foreground",
    "cursor-color",
    "cursor-text",
    "selection-background",
    "selection-foreground",
    "selection-inactive-background",
    "selection-inactive-foreground",
];

/// `parseGhosttyConfig` — `key = value` lines, `#`/`;` comments at line
/// start. A `#` inside a value is data, not a comment.
pub fn parse_ghostty_config(text: &str) -> Vec<ConfigEntry> {
    let mut entries = Vec::new();
    for raw in text.lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') || line.starts_with(';') {
            continue;
        }
        let Some(eq) = line.find('=') else {
            continue;
        };
        let key = line[..eq].trim().to_lowercase();
        let value = line[eq + 1..].trim();
        if !key.is_empty() && !value.is_empty() {
            entries.push(ConfigEntry {
                key,
                value: value.to_string(),
                dir: None,
            });
        }
    }
    entries
}

fn unquote(value: &str) -> &str {
    let v = value.trim();
    if v.len() >= 2
        && ((v.starts_with('"') && v.ends_with('"')) || (v.starts_with('\'') && v.ends_with('\'')))
    {
        return &v[1..v.len() - 1];
    }
    v
}

fn is_hex_color(v: &str) -> bool {
    let hex = v.strip_prefix('#').unwrap_or(v);
    matches!(hex.len(), 3 | 4 | 6 | 8) && hex.bytes().all(|b| b.is_ascii_hexdigit())
}

fn normalize_hex(value: &str) -> Option<String> {
    let v = unquote(value);
    if !is_hex_color(v) {
        return None;
    }
    let hex = v.strip_prefix('#').unwrap_or(v);
    if hex.len() == 3 || hex.len() == 4 {
        // #rgb / #rgba -> #rrggbb (alpha dropped; the surface is opaque)
        let c: Vec<char> = hex.chars().collect();
        return Some(format!("#{}{}{}{}{}{}", c[0], c[0], c[1], c[1], c[2], c[2]));
    }
    Some(format!("#{}", hex[..6].to_lowercase()))
}

fn is_css_color_fn(v: &str) -> bool {
    let lower = v.to_lowercase();
    ["rgb(", "hsl(", "hwb(", "lab(", "lch(", "oklab(", "oklch("]
        .iter()
        .any(|p| lower.starts_with(p))
}

fn color_value(value: &str) -> Option<String> {
    if let Some(hex) = normalize_hex(value) {
        return Some(hex);
    }
    let v = value.trim();
    is_css_color_fn(v).then(|| v.to_string())
}

/// `cursor-color`/`cursor-text` also accept the Ghostty keywords
/// `cell-foreground`/`cell-background` (upstream issue #382): they name
/// the colour of the cell under the cursor, resolved at paint time.
const CELL_COLOR_KEYWORDS: [&str; 2] = ["cell-foreground", "cell-background"];

fn cursor_color_value(value: &str) -> Option<String> {
    let v = unquote(value).to_lowercase();
    if CELL_COLOR_KEYWORDS.contains(&v.as_str()) {
        return Some(v);
    }
    color_value(value)
}

/// `theme = dark:Foo,light:Bar` or plain `theme = Foo`
/// (`parseThemeSpec`).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ThemeSpec {
    pub dark: Option<String>,
    pub light: Option<String>,
    pub name: Option<String>,
}

pub fn parse_theme_spec(value: &str) -> ThemeSpec {
    let mut out = ThemeSpec::default();
    for part in value.split(',').map(str::trim).filter(|p| !p.is_empty()) {
        let variant = part
            .split_once(':')
            .map(|(k, _)| k.trim().to_lowercase());
        match variant.as_deref() {
            Some("dark") | Some("light") => {
                let name = part.split_once(':').map(|(_, n)| n.trim()).unwrap_or("");
                if !name.is_empty() {
                    if variant.as_deref() == Some("dark") {
                        out.dark = Some(name.to_string());
                    } else {
                        out.light = Some(name.to_string());
                    }
                }
            }
            _ => out.name = Some(part.to_string()),
        }
    }
    out
}

fn ghostty_bool(value: &str) -> Option<bool> {
    match unquote(value).to_lowercase().as_str() {
        "true" | "yes" | "on" | "1" => Some(true),
        "false" | "no" | "off" | "0" => Some(false),
        _ => None,
    }
}

fn ghostty_number(value: &str) -> Option<f64> {
    unquote(value).parse::<f64>().ok().filter(|n| n.is_finite())
}

/// TS `isAbsolute` + the drive-letter form theme names use — host-
/// independent so Windows-authored configs resolve on any host.
fn is_absolute_spec(v: &str) -> bool {
    Path::new(v).is_absolute()
        || (v.len() >= 3
            && v.as_bytes()[0].is_ascii_alphabetic()
            && v.as_bytes()[1] == b':'
            && (v.as_bytes()[2] == b'\\' || v.as_bytes()[2] == b'/'))
}

/// `resolveImagePath` — `~` expands to home, relative paths resolve
/// against the declaring file's directory (falling back to the main
/// config's directory for theme files). Only PNG/JPEG survive.
fn resolve_image_path(
    value: &str,
    entry_dir: Option<&Path>,
    fallback_dir: Option<&Path>,
    home: &Path,
) -> Option<String> {
    let mut v = unquote(value).to_string();
    if v.is_empty() {
        return None;
    }
    if v == "~" {
        v = home.to_string_lossy().into_owned();
    } else if v.starts_with("~/") || v.starts_with("~\\") {
        // `join(home, v.slice(1))` — Node's join concatenates, it does
        // not reset on the "/"-prefixed remainder.
        v = home.join(&v[2..]).to_string_lossy().into_owned();
    }
    if !is_absolute_spec(&v) {
        let base = entry_dir.or(fallback_dir)?;
        v = base.join(&v).to_string_lossy().into_owned();
    }
    let ext = Path::new(&v)
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_lowercase());
    IMAGE_EXTENSIONS.contains(&ext.as_deref().unwrap_or(""))
        .then_some(v)
}

/// `applyColorEntries` — theme colors are the base; explicit keys
/// override. `home` resolves `~` in `background-image` paths.
fn apply_color_entries(
    palette: &mut GhosttyPalette,
    entries: &[ConfigEntry],
    fallback_dir: Option<&Path>,
    home: &Path,
) {
    // Resolve the effective `background-image` first so its sub-keys
    // apply regardless of directive order (Ghostty keys are
    // order-independent). The last `background-image` in the array
    // wins; an unsupported path clears any image an earlier
    // theme/config entry set.
    let mut image_path: Option<Option<String>> = None;
    for entry in entries {
        if entry.key == "background-image" {
            image_path = Some(resolve_image_path(
                &entry.value,
                entry.dir.as_deref(),
                fallback_dir,
                home,
            ));
        }
    }
    if let Some(path) = image_path {
        palette.background_image = path.map(|p| match palette.background_image.take() {
            Some(prev) => GhosttyBackgroundImage { path: p, ..prev },
            None => GhosttyBackgroundImage {
                path: p,
                opacity: None,
                position: None,
                fit: None,
                repeat: None,
            },
        });
    }
    for entry in entries {
        let ConfigEntry { key, value, .. } = entry;
        if key == "background-image" {
            continue;
        }
        if COLOR_KEYS.contains(&key.as_str()) {
            let color = if key == "cursor-color" || key == "cursor-text" {
                cursor_color_value(value)
            } else {
                color_value(value)
            };
            let Some(color) = color else { continue };
            match key.as_str() {
                "background" => palette.background = Some(color),
                "foreground" => palette.foreground = Some(color),
                "cursor-color" => palette.cursor_color = Some(color),
                "cursor-text" => palette.cursor_text = Some(color),
                "selection-background" => palette.selection_background = Some(color),
                "selection-foreground" => palette.selection_foreground = Some(color),
                _ => {}
            }
            continue;
        }
        if key == "palette" {
            // `palette = 0=#hex` — index may be dec/0x/0b/0o, the color
            // may omit '#'.
            for token in value.split([',', ' ', '\t']).filter(|t| !t.is_empty()) {
                let Some((idx_text, color_text)) = token.split_once('=') else {
                    continue;
                };
                let idx_text = idx_text.trim();
                let index = parse_palette_index(idx_text);
                let Some(index) = index else { continue };
                if !(0..16).contains(&index) {
                    continue;
                }
                if let Some(color) = color_value(color_text.trim()) {
                    palette.palette[index as usize] = Some(color);
                }
            }
            continue;
        }
        // `background-opacity` and the `background-image` sub-keys —
        // the sub-keys only take effect once a `background-image`
        // path exists, matching Ghostty where they configure the
        // image, not the window background.
        match key.as_str() {
            "background-opacity" => {
                if let Some(n) = ghostty_number(value) {
                    palette.background_opacity = Some(n.clamp(0.0, 1.0));
                }
            }
            "background-image-opacity" => {
                if let (Some(n), Some(img)) = (ghostty_number(value), palette.background_image.as_mut())
                {
                    if n >= 0.0 {
                        img.opacity = Some(n);
                    }
                }
            }
            "background-image-position" => {
                let v = unquote(value).to_lowercase();
                if IMAGE_POSITIONS.contains(&v.as_str()) {
                    if let Some(img) = palette.background_image.as_mut() {
                        img.position = Some(v);
                    }
                }
            }
            "background-image-fit" => {
                let v = unquote(value).to_lowercase();
                if IMAGE_FITS.contains(&v.as_str()) {
                    if let Some(img) = palette.background_image.as_mut() {
                        img.fit = Some(v);
                    }
                }
            }
            "background-image-repeat" => {
                if let (Some(b), Some(img)) = (ghostty_bool(value), palette.background_image.as_mut()) {
                    img.repeat = Some(b);
                }
            }
            _ => {}
        }
    }
}

/// `palette` index formats: `0x…` hex, `0b…` binary, `0o…` octal, or
/// decimal (`PALETTE_INDEX` in the TS source).
fn parse_palette_index(text: &str) -> Option<i64> {
    let t = text.trim();
    let digits_ok = |s: &str, radix: u32| {
        !s.is_empty() && s.chars().all(|c| c.is_digit(radix))
    };
    if let Some(hex) = t.strip_prefix("0x").or_else(|| t.strip_prefix("0X")) {
        return digits_ok(hex, 16).then(|| i64::from_str_radix(hex, 16).ok()).flatten();
    }
    if let Some(bin) = t.strip_prefix("0b").or_else(|| t.strip_prefix("0B")) {
        return digits_ok(bin, 2).then(|| i64::from_str_radix(bin, 2).ok()).flatten();
    }
    if let Some(oct) = t.strip_prefix("0o").or_else(|| t.strip_prefix("0O")) {
        return digits_ok(oct, 8).then(|| i64::from_str_radix(oct, 8).ok()).flatten();
    }
    if !t.is_empty() && t.bytes().all(|b| b.is_ascii_digit()) {
        return t.parse::<i64>().ok();
    }
    None
}

/// Last `theme =` wins, matching Ghostty's key override semantics.
fn theme_spec_entries(entries: &[ConfigEntry]) -> Option<ThemeSpec> {
    let spec = entries.iter().rev().find(|e| e.key == "theme")?.value.clone();
    Some(parse_theme_spec(&spec))
}

/// `resolveGhosttyPalette` — theme colors are the base, explicit user
/// config keys override. `read_theme` maps a theme name (or absolute
/// path) to file contents. `prefer_dark` selects the `dark:`/`light:`
/// variant and the fallback mode. `home` resolves `~` image paths.
pub fn resolve_ghostty_palette(
    config_entries: &[ConfigEntry],
    read_theme: &dyn Fn(&str) -> Option<String>,
    prefer_dark: bool,
    config_dir: Option<&Path>,
    home: &Path,
) -> Option<GhosttyPalette> {
    let mode = if prefer_dark {
        GhosttyMode::Dark
    } else {
        GhosttyMode::Light
    };
    let spec = theme_spec_entries(config_entries);
    // Ghostty's built-in default when `theme` is unset is its dark
    // default style; it ships as a regular theme file inside the app
    // bundle.
    let theme_name = spec
        .as_ref()
        .and_then(|s| {
            if prefer_dark {
                s.dark.clone()
            } else {
                s.light.clone()
            }
        })
        .or_else(|| spec.as_ref().and_then(|s| s.name.clone()))
        .or_else(|| spec.as_ref().and_then(|s| s.dark.clone()))
        .or_else(|| spec.as_ref().and_then(|s| s.light.clone()))
        .unwrap_or_else(|| "Ghostty Default Style Dark".to_string());
    let mut palette = GhosttyPalette {
        background: None,
        foreground: None,
        palette: [const { None }; 16],
        cursor_color: None,
        cursor_text: None,
        selection_background: None,
        selection_foreground: None,
        background_opacity: None,
        background_image: None,
        theme_name: Some(theme_name.clone()),
        mode,
    };

    if let Some(text) = read_theme(&theme_name) {
        // Theme-file entries carry no `dir` upstream — relative image
        // paths fall back to `config_dir` (the main config's dir).
        let theme_entries = parse_ghostty_config(&text);
        apply_color_entries(&mut palette, &theme_entries, config_dir, home);
        palette.theme_name = Some(theme_name.clone());
    }
    // Unknown theme: Ghostty would warn and use defaults; explicit
    // user overrides still apply so partial sync keeps working.
    apply_color_entries(&mut palette, config_entries, config_dir, home);

    // Nothing resolvable at all -> the caller falls back to the T3
    // theme.
    if palette.background.is_none()
        && palette.foreground.is_none()
        && palette.palette.iter().all(Option::is_none)
        && palette.cursor_color.is_none()
        && palette.cursor_text.is_none()
        && palette.selection_background.is_none()
        && palette.selection_foreground.is_none()
        && palette.background_image.is_none()
        && palette.background_opacity.is_none()
    {
        return None;
    }
    // Mode follows the resolved background luminance when known (a
    // plain `theme = DarkName` stays dark even on a light OS), else
    // the requested dark/light preference.
    if let Some(bg) = palette.background.as_deref() {
        let hex = bg.strip_prefix('#').unwrap_or(bg);
        if hex.len() == 6 && hex.bytes().all(|b| b.is_ascii_hexdigit()) {
            let chan = |i: usize| u32::from_str_radix(&hex[i..i + 2], 16).unwrap_or(0) as f64 / 255.0;
            let lum = 0.2126 * chan(0) + 0.7152 * chan(2) + 0.0722 * chan(4);
            palette.mode = if lum < 0.5 {
                GhosttyMode::Dark
            } else {
                GhosttyMode::Light
            };
        }
    }
    Some(palette)
}

// --- filesystem discovery -------------------------------------------------

/// `ghosttyConfigPaths` — the platform config file candidates, in
/// priority order. `env` supplies `APPDATA`/`XDG_CONFIG_HOME`;
/// `platform` selects the branch (`ghosttyConfigPaths`'s third arg).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GhosttyPlatform {
    MacOS,
    Windows,
    Linux,
}

pub fn current_platform() -> GhosttyPlatform {
    match std::env::consts::OS {
        "macos" => GhosttyPlatform::MacOS,
        "windows" => GhosttyPlatform::Windows,
        _ => GhosttyPlatform::Linux,
    }
}

pub fn ghostty_config_paths(
    env: &HashMap<String, String>,
    home: &Path,
    platform: GhosttyPlatform,
) -> Vec<PathBuf> {
    let mut paths = Vec::new();
    if platform == GhosttyPlatform::Windows {
        let appdata = env
            .get("APPDATA")
            .map(PathBuf::from)
            .unwrap_or_else(|| home.join("AppData").join("Roaming"));
        paths.push(appdata.join("ghostty").join("config"));
        if let Some(xdg) = env.get("XDG_CONFIG_HOME") {
            paths.push(PathBuf::from(xdg).join("ghostty").join("config"));
        }
    } else {
        let xdg = env
            .get("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|| home.join(".config"));
        paths.push(xdg.join("ghostty").join("config"));
    }
    paths
}

/// `ghosttyThemeDirs` — user theme dir first so custom themes shadow
/// built-ins of the same name.
pub fn ghostty_theme_dirs(
    env: &HashMap<String, String>,
    home: &Path,
    platform: GhosttyPlatform,
) -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    // `configHome`: XDG_CONFIG_HOME, else APPDATA/../../.config on
    // Windows (home-relative `.config`), else home/.config.
    let config_home = if let Some(xdg) = env.get("XDG_CONFIG_HOME") {
        PathBuf::from(xdg)
    } else if platform == GhosttyPlatform::Windows {
        let appdata = env
            .get("APPDATA")
            .map(PathBuf::from)
            .unwrap_or_else(|| home.join("AppData").join("Roaming"));
        appdata.join("..").join("..").join(".config")
    } else {
        home.join(".config")
    };
    dirs.push(config_home.join("ghostty").join("themes"));
    match platform {
        GhosttyPlatform::MacOS => {
            for app in [
                PathBuf::from("/Applications/Ghostty.app"),
                home.join("Applications").join("Ghostty.app"),
            ] {
                dirs.push(app.join("Contents").join("Resources").join("ghostty").join("themes"));
            }
        }
        GhosttyPlatform::Windows => {
            let local = env
                .get("LOCALAPPDATA")
                .map(PathBuf::from)
                .unwrap_or_else(|| home.join("AppData").join("Local"));
            dirs.push(
                local
                    .join("Programs")
                    .join("Ghostty")
                    .join("resources")
                    .join("ghostty")
                    .join("themes"),
            );
        }
        GhosttyPlatform::Linux => {
            dirs.push(PathBuf::from("/usr/share/ghostty/ghostty/themes"));
            dirs.push(PathBuf::from("/usr/local/share/ghostty/themes"));
        }
    }
    dirs
}

/// `readConfigWithIncludes` — the config file plus its `config-file`
/// includes. Per Ghostty semantics, included files load after the
/// entire including file, in directive order; `?`-prefixed paths
/// suppress missing-file errors; cycles are ignored. Paths are
/// relative to the file containing the directive.
pub fn read_config_with_includes(
    path: &Path,
    seen: &mut HashSet<PathBuf>,
) -> Vec<ConfigEntry> {
    let resolved = path.to_path_buf();
    if !seen.insert(resolved.clone()) {
        return Vec::new();
    }
    let Ok(meta) = fs::metadata(&resolved) else {
        return Vec::new();
    };
    if !meta.is_file() {
        return Vec::new();
    }
    let Ok(text) = fs::read_to_string(&resolved) else {
        return Vec::new();
    };
    let dir = resolved.parent().map(Path::to_path_buf);
    // Stamp each entry with the directory of the file it came from so
    // relative paths (e.g. `background-image`) resolve like Ghostty's.
    let mut entries: Vec<ConfigEntry> = parse_ghostty_config(&text)
        .into_iter()
        .map(|mut e| {
            e.dir = dir.clone();
            e
        })
        .collect();
    let includes: Vec<String> = entries
        .iter()
        .filter(|e| e.key == "config-file")
        .map(|e| e.value.clone())
        .collect();
    for value in includes {
        let mut spec = unquote(&value).to_string();
        let optional = spec.starts_with('?');
        if optional {
            spec = spec[1..].to_string();
        }
        let child = if is_absolute_spec(&spec) {
            PathBuf::from(spec)
        } else {
            match &dir {
                Some(d) => d.join(spec),
                None => PathBuf::from(spec),
            }
        };
        if optional {
            match fs::metadata(&child) {
                Ok(m) if m.is_file() => {}
                _ => continue,
            }
        }
        entries.extend(read_config_with_includes(&child, seen));
    }
    entries
}

/// Read the first existing config file; `None` when none exists.
pub fn read_ghostty_config(paths: &[PathBuf]) -> Option<Vec<ConfigEntry>> {
    for path in paths {
        if let Ok(meta) = fs::metadata(path) {
            if meta.is_file() {
                return Some(read_config_with_includes(path, &mut HashSet::new()));
            }
        }
    }
    None
}

/// `createThemeReader` — theme name (lowercased basename) -> file.
/// User theme dirs come first so custom themes shadow built-ins.
pub struct ThemeReader {
    index: HashMap<String, PathBuf>,
    cache: RefCell<HashMap<String, Option<String>>>,
}

impl ThemeReader {
    pub fn new(dirs: &[PathBuf]) -> Self {
        let mut index = HashMap::new();
        for dir in dirs {
            let Ok(names) = fs::read_dir(dir) else {
                continue;
            };
            for name in names.flatten() {
                let key = name.file_name().to_str().unwrap_or("").to_lowercase();
                index.entry(key).or_insert_with(|| name.path());
            }
        }
        ThemeReader {
            index,
            cache: RefCell::new(HashMap::new()),
        }
    }

    /// `readTheme(name)` — absolute paths load the file directly;
    /// names resolve through the lowercased index with a cache.
    pub fn read(&self, name: &str) -> Option<String> {
        let key = name.trim();
        if is_absolute_spec(key) {
            return fs::read_to_string(key).ok();
        }
        let lower = key.to_lowercase();
        if let Some(hit) = self.cache.borrow().get(&lower) {
            return hit.clone();
        }
        let found = self
            .index
            .get(&lower)
            .and_then(|p| fs::read_to_string(p).ok());
        self.cache
            .borrow_mut()
            .insert(lower, found.clone());
        found
    }
}

fn home_dir() -> Option<PathBuf> {
    std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(PathBuf::from)
}

// --- palette derivation (`[data-appearance="ghostty"]` remap) -----------

/// `color-mix(in srgb, a wa%, b)` — `wa` of `a` plus the remainder of
/// `b`, interpolated in sRGB (the CSS function the ghostty token block
/// uses throughout). Alpha mixes the same way.
fn mix_srgb(a: Hsla, wa: f32, b: Hsla) -> Hsla {
    let wb = 1.0 - wa;
    let (ar, ag, ab, aa) = {
        let c = a.to_rgb();
        (c.r, c.g, c.b, c.a)
    };
    let (br, bg_, bb, ba) = {
        let c = b.to_rgb();
        (c.r, c.g, c.b, c.a)
    };
    gpui::Rgba {
        r: ar * wa + br * wb,
        g: ag * wa + bg_ * wb,
        b: ab * wa + bb * wb,
        a: aa * wa + ba * wb,
    }
    .into()
}

/// A resolved CSS colour string → `Hsla`; `cell-*` cursor keywords
/// resolve against the surface colours like Ghostty's paint-time
/// resolution (upstream issue #382).
fn css_color(value: Option<&str>, fg: Hsla, bg: Hsla) -> Option<Hsla> {
    let v = value?;
    match v.to_lowercase().as_str() {
        "cell-foreground" => Some(fg),
        "cell-background" => Some(bg),
        _ => parse_color(v),
    }
}

/// `derive_palette` — the `:root[data-appearance="ghostty"]` token
/// remap (`src/index.css`, issue #807). Surface, text, border and
/// hover roles keep the T3 hierarchy; only the color sources change to
/// the resolved Ghostty palette. `base` is the light/dark token set
/// for the palette's resolved mode — every role the ghostty block
/// does not list keeps its base value, matching the CSS cascade.
pub fn derive_palette(base: &Palette, g: &GhosttyPalette) -> Palette {
    let mut p = *base;
    // `resolveDark()` upstream: while ghostty sync is active the
    // palette's resolved mode decides dark/light-conditional roles.
    p.is_dark = matches!(g.mode, GhosttyMode::Dark);
    // `--ghostty-bg`/`--ghostty-fg` fallbacks follow the resolved
    // palette mode (`resolveDark()` upstream).
    let (bg_fallback, fg_fallback) = match g.mode {
        GhosttyMode::Dark => ("#000000", "#f4f4f5"),
        GhosttyMode::Light => ("#fafafa", "#18181b"),
    };
    let bg = parse_color(g.background.as_deref().unwrap_or(bg_fallback))
        .unwrap_or(base.background);
    let fg = parse_color(g.foreground.as_deref().unwrap_or(fg_fallback))
        .unwrap_or(base.foreground);
    // `--ghostty-accent` = palette[12] ?? palette[4] ?? foreground;
    // `--ring` = `var(--ghostty-accent, var(--primary))`.
    let accent = [12usize, 4]
        .iter()
        .find_map(|i| g.palette[*i].as_deref())
        .and_then(parse_color)
        .unwrap_or(fg);

    p.background = bg;
    p.foreground = fg;
    p.card = mix_srgb(bg, 0.96, fg);
    p.card_foreground = fg;
    p.popover = p.card;
    p.popover_foreground = fg;
    p.secondary = mix_srgb(fg, 0.05, bg);
    p.secondary_foreground = fg;
    p.muted = mix_srgb(fg, 0.04, bg);
    p.muted_foreground = mix_srgb(fg, 0.55, bg);
    p.placeholder = p.muted_foreground;
    p.secondary_label = p.muted_foreground;
    p.icon_muted = p.muted_foreground;
    p.accent = mix_srgb(fg, 0.07, bg);
    p.accent_foreground = fg;
    p.message_surface = mix_srgb(bg, 0.90, fg);
    p.message_foreground = fg;
    p.border = mix_srgb(fg, 0.10, bg);
    p.input = mix_srgb(fg, 0.14, bg);
    p.ring = accent;
    p.sidebar = p.card;
    p.sidebar_foreground = fg;
    p.sidebar_muted_foreground = p.muted_foreground;
    p.sidebar_border = p.border;
    p.sidebar_control_surface = p.muted;
    p.sidebar_row_hover = p.accent;
    p.sidebar_row_active = p.accent;
    p.sidebar_row_selected = mix_srgb(fg, 0.12, bg);
    p.sidebar_stage_fade = p.card;
    p.code_background = p.card;
    p.code_foreground = fg;
    p.terminal_background = bg;
    p.terminal_foreground = fg;
    p.terminal_cursor = css_color(g.cursor_color.as_deref(), fg, bg).unwrap_or(fg);
    // `--terminal-selection-background`: `var(--ghostty-selection,
    // color-mix(in srgb, var(--ghostty-fg) 20%, transparent))` — fg at
    // 20% alpha over the surface.
    p.terminal_selection_background = css_color(g.selection_background.as_deref(), fg, bg)
        .unwrap_or_else(|| fg.opacity(0.2));
    // The ANSI 0-15 ramp overrides slot-wise; slots the theme does
    // not set keep the base ramp.
    for (i, slot) in g.palette.iter().enumerate() {
        if let Some(c) = slot.as_deref().and_then(parse_color) {
            p.terminal_ansi[i] = c;
        }
    }
    p
}

/// The `cursor-text` string the terminal surface should receive while
/// ghostty sync is active — the resolver's normalized value (hex,
/// css function, or a `cell-*` keyword the engine resolves at paint
/// time). `None` outside ghostty mode or when unset upstream.
pub fn cursor_text(g: Option<&GhosttyPalette>) -> Option<String> {
    g.and_then(|g| g.cursor_text.clone())
}

/// `getTerminalBackground()` (issue #807) — the window-background
/// alpha and `background-image` the host pushes to every mounted
/// surface. `image` keeps the configured values; the TS
/// `setBackgroundImage` call site applies the scene defaults
/// (`center`/`contain`/no-repeat/opacity 1), mirrored at push time.
#[derive(Debug, Clone, PartialEq)]
pub struct GhosttyTerminalBackground {
    /// `background-opacity`, default 1.
    pub opacity: f64,
    pub image: Option<GhosttyBackgroundImage>,
}

/// `getTerminalBackground` for the resolved palette — `None` input is
/// the upstream inactive-sync result `{ opacity: 1, image: null }`.
pub fn terminal_background(g: Option<&GhosttyPalette>) -> GhosttyTerminalBackground {
    match g {
        Some(g) => GhosttyTerminalBackground {
            opacity: g.background_opacity.unwrap_or(1.0),
            image: g.background_image.clone(),
        },
        None => GhosttyTerminalBackground {
            opacity: 1.0,
            image: None,
        },
    }
}

fn real_env() -> HashMap<String, String> {
    std::env::vars().collect()
}

/// The `GhosttyThemeWatcher.current()` equivalent for the native host:
/// resolve the effective palette from the live Ghostty config +
/// theme dirs. `None` = sync unavailable, the caller keeps the T3
/// theme. File watching is the caller's concern (the host re-resolves
/// on appearance changes and a bounded poll).
pub fn load_palette(prefer_dark: bool) -> Option<GhosttyPalette> {
    let home = home_dir()?;
    let env = real_env();
    let platform = current_platform();
    let config_files = ghostty_config_paths(&env, &home, platform);
    // `configDir()` — the directory of the first existing config file
    // (for relative image paths declared by theme files).
    let config_dir = config_files
        .iter()
        .find(|f| fs::metadata(f).map(|m| m.is_file()).unwrap_or(false))
        .and_then(|f| f.parent().map(Path::to_path_buf));
    let entries = read_ghostty_config(&config_files)?;
    let reader = ThemeReader::new(&ghostty_theme_dirs(&env, &home, platform));
    resolve_ghostty_palette(&entries, &|n| reader.read(n), prefer_dark, config_dir.as_deref(), &home)
}

#[cfg(test)]
mod tests {
    use super::*;

    const THEME: &str = "
palette = 0=#1e1e2e
palette = 1=#f38ba8
palette = 4=#89b4fa
palette = 12=#89b4fa
background = #1e1e2e
foreground = #cdd6f4
cursor-color = #f5e0dc
selection-background = #45475a
selection-foreground = #cdd6f4
";

    fn no_theme(_: &str) -> Option<String> {
        None
    }
    fn theme(_: &str) -> Option<String> {
        Some(THEME.to_string())
    }

    #[test]
    fn parses_key_value_and_skips_comments() {
        let entries = parse_ghostty_config(
            "# comment\nbackground = #000000\n\nforeground = #ffffff ; tail\ntheme = dark:Foo,light:Bar\n",
        );
        let keys: Vec<(&str, &str)> = entries.iter().map(|e| (e.key.as_str(), e.value.as_str())).collect();
        assert_eq!(
            keys,
            [
                ("background", "#000000"),
                ("foreground", "#ffffff ; tail"),
                ("theme", "dark:Foo,light:Bar")
            ]
        );
    }

    #[test]
    fn hash_inside_value_is_data() {
        let entries = parse_ghostty_config("palette = 0=#21252b\nbackground=#000");
        assert_eq!(entries[0].value, "0=#21252b");
        assert_eq!(entries[1].value, "#000");
    }

    #[test]
    fn theme_spec_plain_and_variants() {
        assert_eq!(
            parse_theme_spec("Catppuccin Mocha"),
            ThemeSpec {
                name: Some("Catppuccin Mocha".into()),
                ..Default::default()
            }
        );
        assert_eq!(
            parse_theme_spec("dark:Mocha,light:Latte"),
            ThemeSpec {
                dark: Some("Mocha".into()),
                light: Some("Latte".into()),
                ..Default::default()
            }
        );
    }

    #[test]
    fn theme_colors_apply_for_dark_variant() {
        let entries = parse_ghostty_config("theme = dark:Catppuccin,light:Latte\n");
        let home = Path::new("/nonexistent-home");
        let p = resolve_ghostty_palette(&entries, &theme, true, None, home).unwrap();
        assert_eq!(p.mode, GhosttyMode::Dark);
        assert_eq!(p.theme_name.as_deref(), Some("Catppuccin"));
        assert_eq!(p.background.as_deref(), Some("#1e1e2e"));
        assert_eq!(p.foreground.as_deref(), Some("#cdd6f4"));
        assert_eq!(p.palette[0].as_deref(), Some("#1e1e2e"));
        assert_eq!(p.palette[4].as_deref(), Some("#89b4fa"));
        assert!(p.palette[15].is_none());
        assert_eq!(p.selection_background.as_deref(), Some("#45475a"));
    }

    #[test]
    fn light_variant_selected_by_prefer_dark_false() {
        let entries = parse_ghostty_config("theme = dark:Catppuccin,light:Latte\n");
        let home = Path::new("/nonexistent-home");
        let read = |name: &str| {
            (name == "Latte").then(|| THEME.replace("#1e1e2e", "#eff1f5"))
        };
        let p = resolve_ghostty_palette(&entries, &read, false, None, home).unwrap();
        assert_eq!(p.mode, GhosttyMode::Light);
        assert_eq!(p.theme_name.as_deref(), Some("Latte"));
        assert_eq!(p.background.as_deref(), Some("#eff1f5"));
    }

    #[test]
    fn user_overrides_beat_theme_colors() {
        let entries = parse_ghostty_config(
            "theme = Catppuccin\nbackground = #000000\nforeground = #eeeeee\npalette = 1=#ff0000\n",
        );
        let home = Path::new("/nonexistent-home");
        let p = resolve_ghostty_palette(&entries, &theme, true, None, home).unwrap();
        assert_eq!(p.background.as_deref(), Some("#000000"));
        assert_eq!(p.foreground.as_deref(), Some("#eeeeee"));
        assert_eq!(p.palette[1].as_deref(), Some("#ff0000"));
        assert_eq!(p.palette[0].as_deref(), Some("#1e1e2e"));
    }

    #[test]
    fn short_hex_normalizes_to_rrggbb() {
        let entries = parse_ghostty_config("background = #abc\nforeground = #abcd\n");
        let home = Path::new("/nonexistent-home");
        let p = resolve_ghostty_palette(&entries, &no_theme, true, None, home).unwrap();
        assert_eq!(p.background.as_deref(), Some("#aabbcc"));
        assert_eq!(p.foreground.as_deref(), Some("#aabbcc"));
    }

    #[test]
    fn empty_or_invalid_config_resolves_to_none() {
        let home = Path::new("/nonexistent-home");
        assert!(resolve_ghostty_palette(&[], &no_theme, true, None, home).is_none());
        let entries = parse_ghostty_config("font-size = 14\nwindow-padding-x = 4\n");
        assert!(resolve_ghostty_palette(&entries, &no_theme, true, None, home).is_none());
    }

    #[test]
    fn cursor_text_parses_colours_and_cell_keywords() {
        let home = Path::new("/nonexistent-home");
        let entries = parse_ghostty_config(
            "background = #1e1e2e\ncursor-color = #f5e0dc\ncursor-text = #111111\n",
        );
        let p = resolve_ghostty_palette(&entries, &no_theme, true, None, home).unwrap();
        assert_eq!(p.cursor_color.as_deref(), Some("#f5e0dc"));
        assert_eq!(p.cursor_text.as_deref(), Some("#111111"));

        let kw = parse_ghostty_config("cursor-text = cell-foreground\n");
        let kw = resolve_ghostty_palette(&kw, &no_theme, true, None, home).unwrap();
        assert_eq!(kw.cursor_text.as_deref(), Some("cell-foreground"));

        let kw2 = parse_ghostty_config("cursor-color = cell-background\ncursor-text = CELL-BACKGROUND\n");
        let kw2 = resolve_ghostty_palette(&kw2, &no_theme, true, None, home).unwrap();
        assert_eq!(kw2.cursor_color.as_deref(), Some("cell-background"));
        assert_eq!(kw2.cursor_text.as_deref(), Some("cell-background"));
    }

    #[test]
    fn cursor_text_only_config_still_resolves() {
        let home = Path::new("/nonexistent-home");
        let entries = parse_ghostty_config("cursor-text = #123456\n");
        let p = resolve_ghostty_palette(&entries, &no_theme, true, None, home).unwrap();
        assert_eq!(p.cursor_text.as_deref(), Some("#123456"));
        assert!(p.background.is_none());
    }

    #[test]
    fn unknown_theme_still_applies_overrides() {
        let home = Path::new("/nonexistent-home");
        let entries = parse_ghostty_config("theme = DoesNotExist\nbackground = #101010\n");
        let p = resolve_ghostty_palette(&entries, &no_theme, true, None, home).unwrap();
        assert_eq!(p.background.as_deref(), Some("#101010"));
        assert!(p.foreground.is_none());
    }

    #[test]
    fn theme_reader_finds_files_case_insensitively_user_dir_first() {
        let dir = std::env::temp_dir().join(format!("ghostty-themes-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("My Theme"), THEME).unwrap();
        let reader = ThemeReader::new(std::slice::from_ref(&dir));
        assert!(reader.read("my theme").unwrap().contains("#1e1e2e"));
        assert!(reader.read("missing").is_none());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn palette_index_formats() {
        let home = Path::new("/nonexistent-home");
        let entries = parse_ghostty_config(
            "palette = 0x1=ff0000\npalette = 0o2=00ff00\npalette = 0b11=#0000ff\npalette = 12=123456\n",
        );
        let p = resolve_ghostty_palette(&entries, &no_theme, true, None, home).unwrap();
        assert_eq!(p.palette[1].as_deref(), Some("#ff0000"));
        assert_eq!(p.palette[2].as_deref(), Some("#00ff00"));
        assert_eq!(p.palette[3].as_deref(), Some("#0000ff"));
        assert_eq!(p.palette[12].as_deref(), Some("#123456"));
    }

    #[test]
    fn config_file_includes_override_parent() {
        let dir = std::env::temp_dir().join(format!("ghostty-cfg-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("extra.conf"), "background = #101010\nforeground = #202020\n").unwrap();
        let main = dir.join("config");
        fs::write(&main, "config-file = \"extra.conf\"\nbackground = #000000\n").unwrap();
        let home = Path::new("/nonexistent-home");
        let entries = read_config_with_includes(&main, &mut HashSet::new());
        let p = resolve_ghostty_palette(&entries, &no_theme, true, None, home).unwrap();
        assert_eq!(p.background.as_deref(), Some("#101010"));
        assert_eq!(p.foreground.as_deref(), Some("#202020"));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn optional_missing_include_skipped_and_absolute_theme_path_works() {
        let dir = std::env::temp_dir().join(format!("ghostty-cfg2-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let theme_path = dir.join("mytheme.conf");
        fs::write(&theme_path, "background = #0a0a0a\nforeground = #0b0b0b\n").unwrap();
        let main = dir.join("config");
        fs::write(
            &main,
            format!("config-file = ?\"missing.conf\"\ntheme = {}\n", theme_path.display()),
        )
        .unwrap();
        let home = Path::new("/nonexistent-home");
        let entries = read_config_with_includes(&main, &mut HashSet::new());
        let reader = ThemeReader::new(&[]);
        let p = resolve_ghostty_palette(&entries, &|n| reader.read(n), true, None, home).unwrap();
        assert_eq!(p.background.as_deref(), Some("#0a0a0a"));
        assert_eq!(p.foreground.as_deref(), Some("#0b0b0b"));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn config_paths_cover_xdg_and_platform_defaults() {
        let mut env = HashMap::new();
        let home = Path::new("/home/u");
        let mac = ghostty_config_paths(&env, home, GhosttyPlatform::MacOS);
        assert_eq!(mac[0], PathBuf::from("/home/u/.config/ghostty/config"));
        env.insert("XDG_CONFIG_HOME".into(), "/xdg".into());
        let xdg = ghostty_config_paths(&env, home, GhosttyPlatform::Linux);
        assert_eq!(xdg[0], PathBuf::from("/xdg/ghostty/config"));
        let mut win_env = HashMap::new();
        win_env.insert("APPDATA".into(), "C:\\Users\\u\\AppData\\Roaming".into());
        let win = ghostty_config_paths(&win_env, Path::new("C:\\Users\\u"), GhosttyPlatform::Windows);
        assert!(win[0].to_string_lossy().contains("ghostty"));
    }

    #[test]
    fn background_image_config_parses_all_keys() {
        let home = Path::new("/nonexistent-home");
        let entries = parse_ghostty_config(
            "background = #101010\nforeground = #eeeeee\nbackground-image = \"/tmp/wall.png\"\nbackground-image-fit = cover\nbackground-image-position = top-left\nbackground-image-opacity = 0.5\nbackground-image-repeat = true\n",
        );
        let p = resolve_ghostty_palette(&entries, &no_theme, true, None, home).unwrap();
        assert_eq!(
            p.background_image,
            Some(GhosttyBackgroundImage {
                path: "/tmp/wall.png".into(),
                opacity: Some(0.5),
                position: Some("top-left".into()),
                fit: Some("cover".into()),
                repeat: Some(true),
            })
        );
    }

    #[test]
    fn sub_keys_apply_regardless_of_directive_order() {
        let home = Path::new("/nonexistent-home");
        let entries = parse_ghostty_config(
            "background = #101010\nbackground-image-opacity = 0.4\nbackground-image = \"/tmp/a.jpg\"\n",
        );
        let p = resolve_ghostty_palette(&entries, &no_theme, true, None, home).unwrap();
        let img = p.background_image.unwrap();
        assert_eq!(img.path, "/tmp/a.jpg");
        assert_eq!(img.opacity, Some(0.4));
    }

    #[test]
    fn relative_image_paths_resolve_against_config_dir() {
        let dir = std::env::temp_dir().join(format!("ghostty-img-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let main = dir.join("config");
        fs::write(&main, "background = #101010\nbackground-image = \"wall.png\"\n").unwrap();
        let home = Path::new("/nonexistent-home");
        let entries = read_config_with_includes(&main, &mut HashSet::new());
        let p = resolve_ghostty_palette(&entries, &no_theme, true, None, home).unwrap();
        assert_eq!(
            p.background_image.unwrap().path,
            dir.join("wall.png").to_string_lossy()
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn unsupported_formats_and_missing_values_are_ignored() {
        let home = Path::new("/nonexistent-home");
        let entries = parse_ghostty_config(
            "background = #101010\nbackground-image = \"/tmp/wall.gif\"\nbackground-image-fit = bogus\n",
        );
        let p = resolve_ghostty_palette(&entries, &no_theme, true, None, home).unwrap();
        assert!(p.background_image.is_none());
    }

    #[test]
    fn image_only_config_still_resolves() {
        let home = Path::new("/nonexistent-home");
        let entries = parse_ghostty_config("background-image = \"/tmp/wall.png\"\n");
        let p = resolve_ghostty_palette(&entries, &no_theme, true, None, home).unwrap();
        assert_eq!(p.background_image.unwrap().path, "/tmp/wall.png");
    }

    #[test]
    fn background_opacity_clamps() {
        let home = Path::new("/nonexistent-home");
        let entries = parse_ghostty_config("background = #101010\nbackground-opacity = 1.5\n");
        let p = resolve_ghostty_palette(&entries, &no_theme, true, None, home).unwrap();
        assert_eq!(p.background_opacity, Some(1.0));
    }

    // --- derive_palette (`[data-appearance="ghostty"]` remap) -----------

    fn palette_fixture(mode: GhosttyMode) -> GhosttyPalette {
        let mut palette = [None, None, None, None, None, None, None, None, None, None, None, None, None, None, None, None];
        palette[1] = Some("#f38ba8".into());
        palette[4] = Some("#89b4fa".into());
        palette[12] = Some("#f9e2af".into());
        GhosttyPalette {
            background: Some("#1e1e2e".into()),
            foreground: Some("#cdd6f4".into()),
            palette,
            cursor_color: Some("#f5e0dc".into()),
            cursor_text: Some("cell-background".into()),
            selection_background: Some("#45475a".into()),
            selection_foreground: None,
            background_opacity: None,
            background_image: None,
            theme_name: Some("Catppuccin Mocha".into()),
            mode,
        }
    }

    #[test]
    fn derive_palette_maps_the_ghostty_token_block() {
        use ui_kit::tokens;
        let g = palette_fixture(GhosttyMode::Dark);
        let p = derive_palette(&tokens::dark(), &g);
        let bg = parse_color("#1e1e2e").unwrap();
        let fg = parse_color("#cdd6f4").unwrap();
        assert_eq!(p.background, bg);
        assert_eq!(p.foreground, fg);
        assert!(p.is_dark);
        // `--card` = color-mix(bg 96%, fg) — 4% fg over bg.
        let expected_card = mix_srgb(bg, 0.96, fg);
        assert_eq!(p.card, expected_card);
        assert_eq!(p.popover, expected_card);
        assert_eq!(p.sidebar, expected_card);
        // `--border` = color-mix(fg 10%, bg); `--input` = 14%.
        assert_eq!(p.border, mix_srgb(fg, 0.10, bg));
        assert_eq!(p.input, mix_srgb(fg, 0.14, bg));
        // `--muted-foreground` = color-mix(fg 55%, bg).
        assert_eq!(p.muted_foreground, mix_srgb(fg, 0.55, bg));
        assert_eq!(p.placeholder, p.muted_foreground);
        // `--ring` = palette[12] ?? palette[4] ?? foreground.
        assert_eq!(p.ring, parse_color("#f9e2af").unwrap());
        // Terminal roles follow the ghostty colors.
        assert_eq!(p.terminal_background, bg);
        assert_eq!(p.terminal_foreground, fg);
        assert_eq!(p.terminal_cursor, parse_color("#f5e0dc").unwrap());
        assert_eq!(p.terminal_selection_background, parse_color("#45475a").unwrap());
        // ANSI slots override only where the theme sets them.
        assert_eq!(p.terminal_ansi[1], parse_color("#f38ba8").unwrap());
        assert_eq!(p.terminal_ansi[0], tokens::dark().terminal_ansi[0]);
    }

    #[test]
    fn derive_palette_falls_back_through_the_upstream_chain() {
        use ui_kit::tokens;
        let mut g = palette_fixture(GhosttyMode::Light);
        g.palette[12] = None; // accent falls to palette[4]
        g.selection_background = None; // → fg at 20% alpha
        g.cursor_color = None; // → foreground
        let p = derive_palette(&tokens::light(), &g);
        assert!(!p.is_dark);
        assert_eq!(p.ring, parse_color("#89b4fa").unwrap());
        let fg = parse_color("#cdd6f4").unwrap();
        assert_eq!(p.terminal_cursor, fg);
        let sel = p.terminal_selection_background;
        assert!((sel.a - 0.2).abs() < f32::EPSILON);
        assert_eq!(sel.to_rgb().r, fg.to_rgb().r);
    }

    #[test]
    fn derive_palette_uses_mode_fallbacks_when_colors_unset() {
        use ui_kit::tokens;
        let mut g = palette_fixture(GhosttyMode::Dark);
        g.background = None;
        g.foreground = None;
        let p = derive_palette(&tokens::dark(), &g);
        // `--ghostty-bg`/`--ghostty-fg` fallbacks: #000000 / #f4f4f5.
        assert_eq!(p.terminal_background, parse_color("#000000").unwrap());
        assert_eq!(p.terminal_foreground, parse_color("#f4f4f5").unwrap());
        // Untouched roles keep the base palette (the CSS cascade).
        assert_eq!(p.primary, tokens::dark().primary);
        assert_eq!(p.destructive, tokens::dark().destructive);
    }

    #[test]
    fn cursor_text_passes_through_for_the_surface() {
        let g = palette_fixture(GhosttyMode::Dark);
        assert_eq!(cursor_text(Some(&g)).as_deref(), Some("cell-background"));
        assert_eq!(cursor_text(None), None);
    }
}
