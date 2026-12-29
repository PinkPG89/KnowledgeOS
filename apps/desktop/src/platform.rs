use std::{
    ffi::OsString,
    io,
    path::{Path, PathBuf},
    process::Command,
};

use eframe::egui;

const DESKTOP_DRAFT_DIR_ENV: &str = "KNOWLEDGEOS_DESKTOP_DRAFT_DIR";
const LEGACY_MACOS_DRAFT_DIR_ENV: &str = "KNOWLEDGEOS_MACOS_DRAFT_DIR";
const DESKTOP_ATTACHMENT_DIR_ENV: &str = "KNOWLEDGEOS_DESKTOP_ATTACHMENT_DIR";
const LEGACY_MACOS_ATTACHMENT_DIR_ENV: &str = "KNOWLEDGEOS_MACOS_ATTACHMENT_DIR";

/// OS별 로컬 초안 저장 디렉터리를 결정합니다.
pub(crate) fn default_draft_dir() -> Option<PathBuf> {
    if let Some(dir) =
        env_dir(DESKTOP_DRAFT_DIR_ENV).or_else(|| env_dir(LEGACY_MACOS_DRAFT_DIR_ENV))
    {
        return Some(dir);
    }
    app_data_dir().map(|dir| dir.join("drafts"))
}

/// OS별 첨부파일 로컬 캐시 디렉터리를 결정합니다.
pub(crate) fn default_attachment_dir() -> Option<PathBuf> {
    if let Some(dir) =
        env_dir(DESKTOP_ATTACHMENT_DIR_ENV).or_else(|| env_dir(LEGACY_MACOS_ATTACHMENT_DIR_ENV))
    {
        return Some(dir);
    }
    app_data_dir().map(|dir| dir.join("attachments"))
}

/// 독립 실행 시 기본으로 제안할 로컬 Vault 디렉터리 경로를 반환합니다.
pub(crate) fn default_standalone_vault_dir() -> Option<PathBuf> {
    app_data_dir().map(|dir| dir.join("vault"))
}

/// 독립 실행 시 Vault별 상태·락·런타임 파일을 격리 보관할 루트 디렉터리를 반환합니다.
pub(crate) fn standalone_state_root(vault_hash: &str) -> Option<PathBuf> {
    app_data_dir().map(|dir| dir.join("standalone").join(vault_hash))
}

/// 마지막으로 열었던 독립 실행 로컬 Vault 경로를 불러옵니다.
pub(crate) fn load_last_vault_path() -> Option<PathBuf> {
    let path = app_data_dir()?.join("last-vault.txt");
    let raw = std::fs::read_to_string(path).ok()?;
    let trimmed = raw.trim();
    (!trimmed.is_empty()).then(|| PathBuf::from(trimmed))
}

/// 마지막으로 열었던 독립 실행 로컬 Vault 경로를 기록합니다.
pub(crate) fn save_last_vault_path(vault: &Path) {
    let Some(dir) = app_data_dir() else {
        return;
    };
    let _ = std::fs::create_dir_all(&dir);
    let _ = std::fs::write(
        dir.join("last-vault.txt"),
        vault.to_string_lossy().as_bytes(),
    );
}

fn env_dir(name: &str) -> Option<PathBuf> {
    let value = std::env::var_os(name)?;
    (!value.is_empty()).then(|| PathBuf::from(value))
}

/// 플랫폼 관례에 맞는 사용자 데이터 디렉터리를 반환합니다.
///
/// - macOS: `~/Library/Application Support/KnowledgeOS`
/// - Windows: `%LOCALAPPDATA%\KnowledgeOS` (미설정 시 `%USERPROFILE%\AppData\Local\KnowledgeOS`)
/// - Linux/기타 Unix: `$XDG_DATA_HOME/knowledgeos` (미설정 시 `~/.local/share/knowledgeos`)
pub(crate) fn app_data_dir() -> Option<PathBuf> {
    #[cfg(target_os = "macos")]
    {
        resolve_macos_data_dir(std::env::var_os("HOME"))
    }
    #[cfg(target_os = "windows")]
    {
        resolve_windows_data_dir(
            std::env::var_os("LOCALAPPDATA"),
            std::env::var_os("USERPROFILE"),
        )
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        resolve_linux_data_dir(std::env::var_os("XDG_DATA_HOME"), std::env::var_os("HOME"))
    }
    #[cfg(not(any(unix, target_os = "windows")))]
    {
        None
    }
}

#[cfg_attr(not(any(target_os = "macos", test)), allow(dead_code))]
fn resolve_macos_data_dir(home: Option<OsString>) -> Option<PathBuf> {
    let home = home.filter(|v| !v.is_empty())?;
    Some(
        PathBuf::from(home)
            .join("Library")
            .join("Application Support")
            .join("KnowledgeOS"),
    )
}

#[cfg_attr(not(any(target_os = "windows", test)), allow(dead_code))]
fn resolve_windows_data_dir(
    local_app_data: Option<OsString>,
    user_profile: Option<OsString>,
) -> Option<PathBuf> {
    if let Some(base) = local_app_data.filter(|v| !v.is_empty()) {
        return Some(PathBuf::from(base).join("KnowledgeOS"));
    }
    let profile = user_profile.filter(|v| !v.is_empty())?;
    Some(
        PathBuf::from(profile)
            .join("AppData")
            .join("Local")
            .join("KnowledgeOS"),
    )
}

#[cfg_attr(not(any(all(unix, not(target_os = "macos")), test)), allow(dead_code))]
fn resolve_linux_data_dir(
    xdg_data_home: Option<OsString>,
    home: Option<OsString>,
) -> Option<PathBuf> {
    if let Some(base) = xdg_data_home.filter(|v| !v.is_empty()) {
        return Some(PathBuf::from(base).join("knowledgeos"));
    }
    let home = home.filter(|v| !v.is_empty())?;
    Some(
        PathBuf::from(home)
            .join(".local")
            .join("share")
            .join("knowledgeos"),
    )
}

/// 플랫폼에 맞는 단축키 표기를 반환합니다 (`⌘S` 또는 `Ctrl+S`).
pub(crate) fn shortcut_label(key: &str) -> String {
    format_shortcut(cfg!(target_os = "macos"), key)
}

fn format_shortcut(is_macos: bool, key: &str) -> String {
    if is_macos {
        format!("⌘{key}")
    } else {
        format!("Ctrl+{key}")
    }
}

/// 캐시된 첨부파일을 OS 기본 뷰어로 엽니다.
pub(crate) fn open_with_system_viewer(path: &Path) -> io::Result<()> {
    #[cfg(target_os = "macos")]
    {
        Command::new("open").arg(path).spawn().map(|_| ())
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        Command::new("xdg-open").arg(path).spawn().map(|_| ())
    }
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;

        const CREATE_NO_WINDOW: u32 = 0x0800_0000;

        // 경로를 명령줄 문자열로 이어 붙이지 않고 환경 변수와 -LiteralPath로 전달해
        // 셸 메타문자·공백·한글·대괄호 경로의 주입이나 오파싱을 차단합니다.
        Command::new("powershell.exe")
            .args([
                "-NoProfile",
                "-NonInteractive",
                "-Command",
                "Start-Process -LiteralPath $env:KNOWLEDGEOS_OPEN_PATH",
            ])
            .env("KNOWLEDGEOS_OPEN_PATH", path)
            .creation_flags(CREATE_NO_WINDOW)
            .spawn()
            .map(|_| ())
    }
    #[cfg(not(any(unix, target_os = "windows")))]
    {
        let _ = path;
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "system viewer launch is not supported on this platform",
        ))
    }
}

/// Windows·macOS·Linux 모두에서 안전하게 생성할 수 있는 첨부파일 캐시 파일명을 반환합니다.
///
/// - 금지 문자(`< > : " / \ | ? *`, 제어 문자)는 `_`로 치환합니다.
/// - Windows 예약 장치명(`CON`, `PRN`, `AUX`, `NUL`, `COM1`~`COM9`, `LPT1`~`LPT9`, 확장자·위첨자 포함)과
///   끝의 ASCII 공백·마침표는 안전한 이름으로 보정하면서 확장자(`.png`, `.pdf` 등)는 유지합니다.
pub(crate) fn safe_attachment_file_name(path: &str) -> String {
    let candidate = path.rsplit('/').next().unwrap_or("attachment");
    if candidate.is_empty()
        || candidate == "."
        || candidate == ".."
        || candidate.starts_with('.')
        || candidate.contains(['/', '\\', '\0'])
    {
        return "attachment".into();
    }

    let sanitized: String = candidate
        .chars()
        .map(|ch| {
            if ch.is_control() || matches!(ch, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*')
            {
                '_'
            } else {
                ch
            }
        })
        .collect();

    let trimmed = sanitized.trim_end_matches([' ', '.']);
    if trimmed.is_empty() || trimmed.starts_with('.') {
        return "attachment".into();
    }

    let (stem, ext) = match trimmed.rsplit_once('.') {
        Some((stem, ext)) if !stem.is_empty() && !ext.is_empty() => (stem, Some(ext)),
        _ => (trimmed, None),
    };
    let clean_stem = stem.trim_end_matches([' ', '.']);
    if clean_stem.is_empty() {
        return match ext {
            Some(ext) => format!("attachment.{ext}"),
            None => "attachment".into(),
        };
    }

    let safe_stem = if is_windows_reserved_device_name(clean_stem) {
        format!("_{clean_stem}")
    } else {
        clean_stem.to_owned()
    };

    match ext {
        Some(ext) => format!("{safe_stem}.{ext}"),
        None => safe_stem,
    }
}

fn is_windows_reserved_device_name(stem: &str) -> bool {
    let base = stem.split('.').next().unwrap_or(stem);
    let upper = base.to_ascii_uppercase();
    if matches!(upper.as_str(), "CON" | "PRN" | "AUX" | "NUL") {
        return true;
    }
    if let Some(rest) = upper
        .strip_prefix("COM")
        .or_else(|| upper.strip_prefix("LPT"))
    {
        let mut chars = rest.chars();
        if let (Some(digit), None) = (chars.next(), chars.next()) {
            return matches!(digit, '1'..='9' | '¹' | '²' | '³');
        }
    }
    false
}

/// macOS·Windows·Linux에서 네이티브 시스템 글꼴과 한글 글꼴을 1회 등록하고
/// egui 기본 글꼴을 폴백으로 유지합니다.
pub(crate) fn install_platform_fonts(ctx: &egui::Context) {
    let mut fonts = egui::FontDefinitions::default();
    let mut changed = false;
    let mut has_ui_primary = false;

    if let Some((name, data)) =
        load_first_font("knowledgeos_ui_primary", &ui_primary_font_candidates())
    {
        fonts
            .font_data
            .insert(name.clone(), std::sync::Arc::new(data));
        if let Some(family) = fonts.families.get_mut(&egui::FontFamily::Proportional) {
            family.insert(0, name);
        }
        has_ui_primary = true;
        changed = true;
    }

    if let Some((name, data)) =
        load_first_font("knowledgeos_mono_primary", &mono_primary_font_candidates())
    {
        fonts
            .font_data
            .insert(name.clone(), std::sync::Arc::new(data));
        if let Some(family) = fonts.families.get_mut(&egui::FontFamily::Monospace) {
            family.insert(0, name);
        }
        changed = true;
    }

    if let Some((name, data)) =
        load_first_font("knowledgeos_korean_fallback", &korean_font_candidates())
    {
        fonts
            .font_data
            .insert(name.clone(), std::sync::Arc::new(data));
        if let Some(family) = fonts.families.get_mut(&egui::FontFamily::Proportional) {
            if has_ui_primary {
                // Place Korean native font right after the primary UI Latin font.
                family.insert(1, name.clone());
            } else {
                // Keep egui's default Latin proportional font first when no OS UI font was found.
                family.push(name.clone());
            }
        }
        if let Some(family) = fonts.families.get_mut(&egui::FontFamily::Monospace) {
            // Always append Korean font at the end of Monospace so ASCII code stays fixed-width.
            family.push(name);
        }
        changed = true;
    }

    if changed {
        ctx.set_fonts(fonts);
    }
}

fn load_first_font(name: &str, candidates: &[PathBuf]) -> Option<(String, egui::FontData)> {
    for path in candidates {
        if let Ok(bytes) = std::fs::read(path)
            && !bytes.is_empty()
        {
            return Some((name.to_owned(), egui::FontData::from_owned(bytes)));
        }
    }
    None
}

#[cfg(target_os = "macos")]
fn ui_primary_font_candidates() -> Vec<PathBuf> {
    vec![
        PathBuf::from("/System/Library/Fonts/SFNS.ttf"),
        PathBuf::from("/System/Library/Fonts/Supplemental/Arial Unicode.ttf"),
    ]
}

#[cfg(target_os = "macos")]
fn mono_primary_font_candidates() -> Vec<PathBuf> {
    vec![
        PathBuf::from("/System/Library/Fonts/SFNSMono.ttf"),
        PathBuf::from("/System/Library/Fonts/Menlo.ttc"),
        PathBuf::from("/System/Library/Fonts/Monaco.ttf"),
    ]
}

#[cfg(target_os = "macos")]
fn korean_font_candidates() -> Vec<PathBuf> {
    vec![
        PathBuf::from("/System/Library/Fonts/AppleSDGothicNeo.ttc"),
        PathBuf::from("/System/Library/Fonts/Supplemental/AppleGothic.ttf"),
    ]
}

#[cfg(target_os = "windows")]
fn ui_primary_font_candidates() -> Vec<PathBuf> {
    let fonts_dir = windows_fonts_dir();
    vec![fonts_dir.join("segoeui.ttf")]
}

#[cfg(target_os = "windows")]
fn mono_primary_font_candidates() -> Vec<PathBuf> {
    let fonts_dir = windows_fonts_dir();
    vec![
        fonts_dir.join("CascadiaMono.ttf"),
        fonts_dir.join("consola.ttf"),
    ]
}

#[cfg(target_os = "windows")]
fn korean_font_candidates() -> Vec<PathBuf> {
    let fonts_dir = windows_fonts_dir();
    vec![
        fonts_dir.join("malgun.ttf"),
        fonts_dir.join("gulim.ttc"),
        fonts_dir.join("batang.ttc"),
    ]
}

#[cfg(target_os = "windows")]
fn windows_fonts_dir() -> PathBuf {
    let windir = std::env::var_os("WINDIR")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(r"C:\Windows"));
    windir.join("Fonts")
}

#[cfg(all(unix, not(target_os = "macos")))]
fn ui_primary_font_candidates() -> Vec<PathBuf> {
    vec![
        PathBuf::from("/usr/share/fonts/truetype/noto/NotoSans-Regular.ttf"),
        PathBuf::from("/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf"),
    ]
}

#[cfg(all(unix, not(target_os = "macos")))]
fn mono_primary_font_candidates() -> Vec<PathBuf> {
    vec![
        PathBuf::from("/usr/share/fonts/truetype/jetbrains-mono/JetBrainsMono-Regular.ttf"),
        PathBuf::from("/usr/share/fonts/truetype/dejavu/DejaVuSansMono.ttf"),
    ]
}

#[cfg(all(unix, not(target_os = "macos")))]
fn korean_font_candidates() -> Vec<PathBuf> {
    vec![
        PathBuf::from("/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc"),
        PathBuf::from("/usr/share/fonts/noto-cjk/NotoSansCJK-Regular.ttc"),
        PathBuf::from("/usr/share/fonts/truetype/nanum/NanumGothic.ttf"),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_platform_data_directories() {
        assert_eq!(
            resolve_macos_data_dir(Some(OsString::from("/Users/alice"))),
            Some(PathBuf::from(
                "/Users/alice/Library/Application Support/KnowledgeOS"
            ))
        );
        assert_eq!(
            resolve_windows_data_dir(
                Some(OsString::from(r"C:\Users\alice\AppData\Local")),
                Some(OsString::from(r"C:\Users\alice")),
            ),
            Some(PathBuf::from(r"C:\Users\alice\AppData\Local").join("KnowledgeOS"))
        );
        assert_eq!(
            resolve_windows_data_dir(None, Some(OsString::from(r"C:\Users\alice"))),
            Some(
                PathBuf::from(r"C:\Users\alice")
                    .join("AppData")
                    .join("Local")
                    .join("KnowledgeOS")
            )
        );
        assert_eq!(
            resolve_linux_data_dir(
                Some(OsString::from("/home/alice/.data")),
                Some(OsString::from("/home/alice")),
            ),
            Some(PathBuf::from("/home/alice/.data/knowledgeos"))
        );
        assert_eq!(
            resolve_linux_data_dir(None, Some(OsString::from("/home/alice"))),
            Some(PathBuf::from("/home/alice/.local/share/knowledgeos"))
        );
    }

    #[test]
    fn formats_shortcuts_per_platform() {
        assert_eq!(format_shortcut(true, "S"), "⌘S");
        assert_eq!(format_shortcut(false, "S"), "Ctrl+S");
        assert_eq!(format_shortcut(false, "N"), "Ctrl+N");
    }

    #[test]
    fn sanitizes_windows_unsafe_attachment_names() {
        assert_eq!(
            safe_attachment_file_name("team/notes/_attachments/설계 도표.png"),
            "설계 도표.png"
        );
        assert_eq!(safe_attachment_file_name("dir/CON.png"), "_CON.png");
        assert_eq!(safe_attachment_file_name("dir/nul.pdf"), "_nul.pdf");
        assert_eq!(safe_attachment_file_name("dir/com¹.png"), "_com¹.png");
        assert_eq!(safe_attachment_file_name("dir/a:b?c*d.pdf"), "a_b_c_d.pdf");
        assert_eq!(safe_attachment_file_name("dir/trailing. . "), "trailing");
        assert_eq!(safe_attachment_file_name("dir/.hidden"), "attachment");
    }
}
