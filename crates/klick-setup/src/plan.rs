//! Что уже стоит на компьютере: эта kl!ck (обновить, переустановить, удалить) и прежняя kl!ck от vbu00
//! (0.2–0.3 на ядре в папке `bin`) — её установщик находит и убирает со всеми следами.

use crate::win::{self, Key, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE};
use serde::Serialize;
use std::path::{Component, Path, PathBuf};
use std::time::Duration;

pub const UNINSTALL_KEY: &str = r"SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\klick";
pub const OLD_UNINSTALL_KEY: &str = r"SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\kl!ck";
/// Задача Планировщика, через которую прежняя kl!ck запускалась с правами администратора.
pub const OLD_TASK: &str = "klick-Autostart";
/// Группа правил брандмауэра, которой прежняя kl!ck делала Kill Switch.
pub const OLD_FIREWALL_GROUP: &str = "klick-killswitch";
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
pub const CORE_VERSION: &str = env!("KLICK_CORE_VERSION");

#[derive(Clone, Debug, Serialize)]
pub struct Installed {
    pub version: String,
    pub path: String,
    /// Какая версия стоит относительно этой: `older`, `same`, `newer`.
    pub relation: &'static str,
}

#[derive(Clone, Debug, Serialize)]
pub struct Old {
    pub version: Option<String>,
    /// Папки с программой: из реестра и известные места.
    pub dirs: Vec<String>,
    pub uninstaller: Option<String>,
    /// Настройки прежней версии в профиле пользователя.
    pub data: Option<String>,
    pub task: bool,
}

#[derive(Clone, Debug, Serialize)]
pub struct Info {
    pub version: String,
    pub core_version: String,
    pub default_path: String,
    /// Сколько займёт программа, байт.
    pub size: u64,
    pub installed: Option<Installed>,
    pub old: Option<Old>,
    /// Где лежат профили и настройки — для галочки «Удалить профили…».
    pub data_path: String,
}

pub fn default_path() -> PathBuf {
    let pf = std::env::var_os("ProgramW6432").or_else(|| std::env::var_os("ProgramFiles")).map(PathBuf::from).unwrap_or_else(|| "C:\\Program Files".into());
    pf.join("klick")
}

pub fn detect() -> Info {
    let installed = installed();
    Info {
        version: VERSION.into(),
        core_version: CORE_VERSION.into(),
        default_path: installed.as_ref().map(|i| i.path.clone()).unwrap_or_else(|| default_path().to_string_lossy().into_owned()),
        // Программа и копия установщика, из которой её потом удаляют.
        size: crate::payload::size() + std::env::current_exe().and_then(std::fs::metadata).map(|m| m.len()).unwrap_or(0),
        installed,
        old: old(),
        data_path: data_dir().to_string_lossy().into_owned(),
    }
}

/// Данные службы: профили, подписки, ключи, настройки, журнал.
pub fn data_dir() -> PathBuf {
    std::env::var_os("ProgramData").map(PathBuf::from).unwrap_or_else(|| "C:\\ProgramData".into()).join("klick")
}

pub fn installed() -> Option<Installed> {
    if let Some(k) = Key::open(HKEY_LOCAL_MACHINE, UNINSTALL_KEY) {
        if let Some(path) = k.string("InstallLocation").map(|p| p.trim_matches('"').to_string()) {
            let version = k.string("DisplayVersion").unwrap_or_else(|| "?".into());
            return Some(Installed { relation: relation(&version), version, path });
        }
    }
    let p = default_path();
    p.join("klick-service.exe").exists().then(|| Installed { version: "?".into(), path: p.to_string_lossy().into_owned(), relation: "older" })
}

fn parse(v: &str) -> Vec<u64> {
    v.trim_start_matches('v').split(['.', '-', '+']).map_while(|p| p.parse().ok()).collect()
}

fn relation(installed: &str) -> &'static str {
    let (a, b) = (parse(installed), parse(VERSION));
    if a.is_empty() {
        return "older";
    }
    match a.cmp(&b) {
        std::cmp::Ordering::Less => "older",
        std::cmp::Ordering::Equal => "same",
        std::cmp::Ordering::Greater => "newer",
    }
}

/// Можно ли читать и запускать `UninstallString` из `HKCU`: при повышенных правах — никогда.
pub fn should_use_hkcu_uninstaller(elevated: bool) -> bool {
    !elevated
}

/// Нужно ли искать и удалять прежнюю kl!ck: под учётной записью `SYSTEM` (тихое автообновление) — нет.
pub fn should_detect_old(is_system: bool) -> bool {
    !is_system
}

fn strip_verbatim(path: PathBuf) -> PathBuf {
    let s = path.to_string_lossy();
    if let Some(rest) = s.strip_prefix(r"\\?\") {
        let b = rest.as_bytes();
        if b.len() >= 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && b[2] == b'\\' {
            return PathBuf::from(rest);
        }
    }
    path
}

/// Проверить `InstallLocation` пользовательской прежней установки kl!ck:
/// путь должен быть каноническим строго внутри `%LOCALAPPDATA%\Programs` и не содержать точек повторного анализа.
pub fn validate_per_user_install_location(loc: &Path, local_app_data: &Path) -> Option<PathBuf> {
    if loc.components().any(|c| matches!(c, Component::ParentDir)) || local_app_data.components().any(|c| matches!(c, Component::ParentDir)) {
        return None;
    }
    if win::path_has_reparse_point(local_app_data) {
        return None;
    }
    let programs = local_app_data.join("Programs");
    if win::path_has_reparse_point(&programs) || win::path_has_reparse_point(loc) {
        return None;
    }
    let canon_programs = strip_verbatim(std::fs::canonicalize(&programs).ok()?);
    let canon_loc = strip_verbatim(std::fs::canonicalize(loc).ok()?);
    if win::path_has_reparse_point(&canon_loc) {
        return None;
    }
    let meta = std::fs::symlink_metadata(&canon_loc).ok()?;
    if !meta.is_dir() || win::is_reparse_point(&meta) {
        return None;
    }
    if !win::inside(&canon_loc, &canon_programs) {
        return None;
    }
    Some(canon_loc)
}

fn push_unique_dir(dirs: &mut Vec<PathBuf>, dir: PathBuf) {
    if !dirs.iter().any(|x| x.to_string_lossy().eq_ignore_ascii_case(&dir.to_string_lossy())) {
        dirs.push(dir);
    }
}

fn old() -> Option<Old> {
    old_with(win::is_elevated(), win::is_system())
}

fn old_with(elevated: bool, is_system: bool) -> Option<Old> {
    if !should_detect_old(is_system) {
        return None;
    }
    let mut dirs: Vec<PathBuf> = Vec::new();
    let mut version = None;
    let mut uninstaller = None;
    let local_app_data = std::env::var_os("LOCALAPPDATA").map(PathBuf::from);

    if let Some(k) = Key::open(HKEY_LOCAL_MACHINE, OLD_UNINSTALL_KEY) {
        version = version.or_else(|| k.string("DisplayVersion"));
        if let Some(loc) = k.string("InstallLocation") {
            let p = PathBuf::from(loc.trim_matches('"'));
            if p.exists() && !win::path_has_reparse_point(&p) && win::under_program_files(&p) {
                push_unique_dir(&mut dirs, p);
            }
        }
        uninstaller = k
            .string("UninstallString")
            .map(|u| u.trim_matches('"').to_string())
            .filter(|u| {
                let p = Path::new(u);
                p.exists() && !win::path_has_reparse_point(p) && win::under_program_files(p)
            });
    }

    // Пользовательская установка (HKCU): никогда не запускаем HKCU UninstallString с повышенными правами,
    // а InstallLocation принимаем только внутри %LOCALAPPDATA%\Programs без точек повторного анализа.
    if let Some(k) = Key::open(HKEY_CURRENT_USER, OLD_UNINSTALL_KEY) {
        version = version.or_else(|| k.string("DisplayVersion"));
        if let Some(loc) = k.string("InstallLocation") {
            let raw = PathBuf::from(loc.trim_matches('"'));
            if let Some(valid) = local_app_data.as_deref().and_then(|l| validate_per_user_install_location(&raw, l)) {
                push_unique_dir(&mut dirs, valid);
            }
        }
        if should_use_hkcu_uninstaller(elevated) && uninstaller.is_none() {
            uninstaller = k
                .string("UninstallString")
                .map(|u| u.trim_matches('"').to_string())
                .filter(|u| {
                    let p = Path::new(u);
                    p.exists() && !win::path_has_reparse_point(p)
                });
        }
    }

    let pf = std::env::var_os("ProgramW6432").map(PathBuf::from).unwrap_or_else(|| "C:\\Program Files".into());
    let pf_old = pf.join("kl!ck");
    if pf_old.join("klick.exe").exists() && !win::path_has_reparse_point(&pf_old) {
        push_unique_dir(&mut dirs, pf_old);
    }
    if let Some(local) = local_app_data.as_deref() {
        let user_old = local.join("Programs").join("kl!ck");
        if let Some(valid) = validate_per_user_install_location(&user_old, local) {
            if valid.join("klick.exe").exists() {
                push_unique_dir(&mut dirs, valid);
            }
        }
    }

    dirs.retain(|d| d.exists() && !win::path_has_reparse_point(d));
    let data = old_data().filter(|d| d.exists() && !win::path_has_reparse_point(d)).map(|d| d.to_string_lossy().into_owned());
    let task = win::run(&win::system32("schtasks.exe"), &["/Query", "/TN", OLD_TASK], Duration::from_secs(10)).is_ok_and(|c| c == 0);
    if dirs.is_empty() && data.is_none() && !task && uninstaller.is_none() {
        return None;
    }
    Some(Old { version, dirs: dirs.iter().map(|d| d.to_string_lossy().into_owned()).collect(), uninstaller, data, task })
}

/// Настройки и подписки прежней kl!ck.
pub fn old_data() -> Option<PathBuf> {
    std::env::var_os("LOCALAPPDATA").map(|l| PathBuf::from(l).join("com.vbu00.klick"))
}

/// Проверить папку установки. Ошибка — код для экрана (`path.*`).
///
/// Служба работает от имени системы и запускается из этой папки, поэтому папка не должна
/// лежать там, где обычный пользователь может её подменить: в профилях пользователей
/// (он хозяин всего внутри своего профиля) и в системной папке Windows. Чужая непустая
/// папка тоже не годится: при обновлении и удалении установщик убирает её содержимое.
pub fn check_path(raw: &str) -> Result<PathBuf, &'static str> {
    let s = raw.trim().trim_matches('"').replace('/', "\\");
    let s = s.trim_end_matches('\\');
    let b = s.as_bytes();
    if b.len() < 4 || !b[0].is_ascii_alphabetic() || b[1] != b':' || b[2] != b'\\' {
        return Err("path.absolute");
    }
    if s.chars().count() > 180 {
        return Err("path.long");
    }
    let rest = &s[3..];
    if rest.chars().any(|c| matches!(c, '<' | '>' | ':' | '"' | '|' | '?' | '*') || (c as u32) < 32)
        || rest.split('\\').any(|p| p.is_empty() || p.ends_with(' ') || p.ends_with('.'))
    {
        return Err("path.chars");
    }
    if !Path::new(&s[..3]).exists() {
        return Err("path.drive");
    }
    let path = PathBuf::from(s);
    let windows = std::env::var_os("SystemRoot").map(PathBuf::from).unwrap_or_else(|| "C:\\Windows".into());
    if same(&path, &windows) || win::inside(&path, &windows) {
        return Err("path.system");
    }
    if let Some(users) = std::env::var_os("USERPROFILE").map(PathBuf::from).and_then(|p| p.parent().map(Path::to_path_buf)) {
        if same(&path, &users) || win::inside(&path, &users) {
            return Err("path.profile");
        }
    }
    if path.exists() {
        if !path.is_dir() {
            return Err("path.file");
        }
        let ours = path.join("klick-service.exe").exists();
        let empty = std::fs::read_dir(&path).map(|mut d| d.next().is_none()).unwrap_or(false);
        if !ours && !empty {
            return Err("path.not_empty");
        }
    }
    Ok(path)
}

fn same(a: &Path, b: &Path) -> bool {
    a.to_string_lossy().trim_end_matches('\\').eq_ignore_ascii_case(b.to_string_lossy().trim_end_matches('\\'))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_compare_by_numbers() {
        assert_eq!(parse("0.10.0"), vec![0, 10, 0]);
        assert!(parse("0.4.9") < parse("0.4.10"));
        assert!(parse("v1.2") < parse("1.2.1"));
    }

    #[test]
    fn bad_paths_are_rejected() {
        assert_eq!(check_path("klick"), Err("path.absolute"));
        assert_eq!(check_path(r"\\server\share\klick"), Err("path.absolute"));
        assert_eq!(check_path(r"C:\Program Files\kl|ck"), Err("path.chars"));
        assert_eq!(check_path(r"C:\Program Files\klick."), Err("path.chars"));
        let windows = std::env::var("SystemRoot").unwrap();
        assert_eq!(check_path(&format!(r"{windows}\klick")), Err("path.system"));
        let profile = std::env::var("USERPROFILE").unwrap();
        assert_eq!(check_path(&format!(r"{profile}\klick")), Err("path.profile"));
        assert_eq!(check_path(&windows[..2].to_string()), Err("path.absolute"));
        // Program Files сама по себе — чужая непустая папка.
        assert_eq!(check_path(r"C:\Program Files"), Err("path.not_empty"));
        assert!(check_path(r"C:\Program Files\klick-test-nonexistent").is_ok());
        assert_eq!(check_path(r"C:/Program Files/klick-test-nonexistent/").unwrap(), PathBuf::from(r"C:\Program Files\klick-test-nonexistent"));
    }

    #[test]
    fn elevated_and_system_old_decisions() {
        assert!(!should_use_hkcu_uninstaller(true));
        assert!(should_use_hkcu_uninstaller(false));
        assert!(!should_detect_old(true));
        assert!(should_detect_old(false));
        assert!(old_with(true, true).is_none());
    }

    #[test]
    fn per_user_install_location_validation() {
        let base = std::env::temp_dir().join(format!("klick-plan-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let local_app_data = base.join("LocalAppData");
        let programs = local_app_data.join("Programs");
        let valid_dir = programs.join("kl!ck");
        let outside_dir = base.join("Outside");
        std::fs::create_dir_all(&valid_dir).unwrap();
        std::fs::create_dir_all(&outside_dir).unwrap();

        // Валидный путь внутри %LOCALAPPDATA%\Programs принимается.
        let validated = validate_per_user_install_location(&valid_dir, &local_app_data);
        assert!(validated.is_some());

        // Сама папка Programs, путь с .. и путь вне Programs отвергаются.
        assert!(validate_per_user_install_location(&programs, &local_app_data).is_none());
        assert!(validate_per_user_install_location(&outside_dir, &local_app_data).is_none());
        assert!(validate_per_user_install_location(&programs.join("kl!ck").join("..").join("..").join("Outside"), &local_app_data).is_none());
        assert!(validate_per_user_install_location(Path::new(r"C:\Windows\System32"), &local_app_data).is_none());

        // Junction внутри %LOCALAPPDATA%\Programs, указывающий наружу, должен быть отклонён.
        let junc = programs.join("evil-link");
        let status = std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(&junc)
            .arg(&outside_dir)
            .status()
            .unwrap();
        assert!(status.success());
        assert!(validate_per_user_install_location(&junc, &local_app_data).is_none());

        let _ = std::fs::remove_dir(&junc);
        let _ = std::fs::remove_dir_all(&base);
    }
}
