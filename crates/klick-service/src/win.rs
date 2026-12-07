//! Мелкие обёртки над Windows: объект задания, права на канал, DPAPI, поиск адаптера.

use anyhow::{Context, Result};
use std::ffi::c_void;
use windows::core::PCWSTR;
use windows::Win32::Foundation::{CloseHandle, LocalFree, HANDLE, HLOCAL};
use windows::Win32::NetworkManagement::IpHelper::ConvertInterfaceAliasToLuid;
use windows::Win32::NetworkManagement::Ndis::NET_LUID_LH;
use windows::Win32::Security::Authorization::{ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1};
use windows::Win32::Security::Cryptography::{CryptProtectData, CryptUnprotectData, CRYPTPROTECT_UI_FORBIDDEN, CRYPT_INTEGER_BLOB};
use windows::Win32::Security::{PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES};
use windows::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JobObjectExtendedLimitInformation, SetInformationJobObject,
    JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
};

pub fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// Объект задания: когда служба завершается (даже аварийно), Windows завершает ядро вместе с ней.
pub struct Job(HANDLE);

unsafe impl Send for Job {}
unsafe impl Sync for Job {}

impl Job {
    pub fn kill_on_close() -> Result<Self> {
        unsafe {
            let job = CreateJobObjectW(None, PCWSTR::null()).context("CreateJobObjectW")?;
            let mut info = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
            info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            SetInformationJobObject(
                job,
                JobObjectExtendedLimitInformation,
                &info as *const _ as *const c_void,
                std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
            )
            .context("SetInformationJobObject")?;
            Ok(Job(job))
        }
    }

    pub fn assign(&self, process: *mut c_void) -> Result<()> {
        unsafe { AssignProcessToJobObject(self.0, HANDLE(process)).context("AssignProcessToJobObject") }
    }
}

impl Drop for Job {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseHandle(self.0);
        }
    }
}

/// Права на канал управления в записи SDDL. Живут, пока жив объект.
pub struct PipeSecurity {
    sd: PSECURITY_DESCRIPTOR,
    attrs: SECURITY_ATTRIBUTES,
}

unsafe impl Send for PipeSecurity {}
unsafe impl Sync for PipeSecurity {}

impl PipeSecurity {
    /// Система и администраторы — полный доступ; вошедшие в Windows пользователи — чтение и запись.
    pub fn interactive_users() -> Result<Box<Self>> {
        Self::from_sddl("D:P(A;;GA;;;SY)(A;;GA;;;BA)(A;;GRGW;;;IU)")
    }

    pub fn from_sddl(sddl: &str) -> Result<Box<Self>> {
        let w = wide(sddl);
        let mut sd = PSECURITY_DESCRIPTOR::default();
        unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(PCWSTR(w.as_ptr()), SDDL_REVISION_1, &mut sd, None)
                .context("ConvertStringSecurityDescriptorToSecurityDescriptorW")?;
        }
        let mut me = Box::new(PipeSecurity { sd, attrs: SECURITY_ATTRIBUTES::default() });
        me.attrs.nLength = std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32;
        me.attrs.lpSecurityDescriptor = me.sd.0;
        Ok(me)
    }

    pub fn as_ptr(&mut self) -> *mut c_void {
        &mut self.attrs as *mut SECURITY_ATTRIBUTES as *mut c_void
    }
}

impl Drop for PipeSecurity {
    fn drop(&mut self) {
        unsafe {
            let _ = LocalFree(HLOCAL(self.sd.0));
        }
    }
}

/// Шифрует данные ключом учётной записи, под которой работает процесс.
/// У службы это учётная запись системы: расшифровать может только она.
pub fn protect(data: &[u8]) -> Result<Vec<u8>> {
    unsafe {
        let input = CRYPT_INTEGER_BLOB { cbData: data.len() as u32, pbData: data.as_ptr() as *mut u8 };
        let mut out = CRYPT_INTEGER_BLOB::default();
        CryptProtectData(&input, PCWSTR::null(), None, None, None, CRYPTPROTECT_UI_FORBIDDEN, &mut out).context("CryptProtectData")?;
        let bytes = std::slice::from_raw_parts(out.pbData, out.cbData as usize).to_vec();
        let _ = LocalFree(HLOCAL(out.pbData as *mut c_void));
        Ok(bytes)
    }
}

pub fn unprotect(data: &[u8]) -> Result<Vec<u8>> {
    unsafe {
        let input = CRYPT_INTEGER_BLOB { cbData: data.len() as u32, pbData: data.as_ptr() as *mut u8 };
        let mut out = CRYPT_INTEGER_BLOB::default();
        CryptUnprotectData(&input, None, None, None, None, CRYPTPROTECT_UI_FORBIDDEN, &mut out).context("CryptUnprotectData")?;
        let bytes = std::slice::from_raw_parts(out.pbData, out.cbData as usize).to_vec();
        let _ = LocalFree(HLOCAL(out.pbData as *mut c_void));
        Ok(bytes)
    }
}

/// LUID сетевого адаптера по имени, например `klick`. Нет адаптера — `None`.
pub fn interface_luid(alias: &str) -> Option<u64> {
    let w = wide(alias);
    let mut luid = NET_LUID_LH::default();
    let rc = unsafe { ConvertInterfaceAliasToLuid(PCWSTR(w.as_ptr()), &mut luid) };
    if rc.is_ok() {
        Some(unsafe { luid.Value })
    } else {
        None
    }
}

/// Поднят ли адаптер TUN ядра.
pub fn tun_up() -> bool {
    interface_luid(crate::engine::TUN_DEVICE).is_some()
}

/// Папка данных рабочей службы: доступ только у системы и администраторов, с наследованием.
/// Там лежат ключи серверов, поэтому обычные программы пользователя их читать не должны.
pub fn restrict_to_admins(path: &std::path::Path) -> Result<()> {
    use windows::Win32::Foundation::BOOL;
    use windows::Win32::Security::Authorization::{SetNamedSecurityInfoW, SE_FILE_OBJECT};
    use windows::Win32::Security::{GetSecurityDescriptorDacl, ACL, DACL_SECURITY_INFORMATION, PROTECTED_DACL_SECURITY_INFORMATION, PSID};
    let sddl = wide("D:P(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)");
    let target = wide(&path.to_string_lossy());
    unsafe {
        let mut sd = PSECURITY_DESCRIPTOR::default();
        ConvertStringSecurityDescriptorToSecurityDescriptorW(PCWSTR(sddl.as_ptr()), SDDL_REVISION_1, &mut sd, None)
            .context("ConvertStringSecurityDescriptorToSecurityDescriptorW")?;
        let mut present = BOOL(0);
        let mut defaulted = BOOL(0);
        let mut dacl: *mut ACL = std::ptr::null_mut();
        let result = GetSecurityDescriptorDacl(sd, &mut present, &mut dacl, &mut defaulted).context("GetSecurityDescriptorDacl").and_then(|_| {
            SetNamedSecurityInfoW(
                PCWSTR(target.as_ptr()),
                SE_FILE_OBJECT,
                DACL_SECURITY_INFORMATION | PROTECTED_DACL_SECURITY_INFORMATION,
                PSID::default(),
                PSID::default(),
                Some(dacl),
                None,
            )
            .ok()
            .context("SetNamedSecurityInfoW")
        });
        let _ = LocalFree(HLOCAL(sd.0));
        result
    }
}

/// Свободный порт на 127.0.0.1 для служебных входов ядра.
pub fn free_port() -> Result<u16> {
    let l = std::net::TcpListener::bind("127.0.0.1:0")?;
    Ok(l.local_addr()?.port())
}

pub fn is_elevated() -> bool {
    use windows::Win32::Security::{GetTokenInformation, TokenElevation, TOKEN_ELEVATION, TOKEN_QUERY};
    use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
    unsafe {
        let mut token = HANDLE::default();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token).is_err() {
            return false;
        }
        let mut elevation = TOKEN_ELEVATION::default();
        let mut len = 0u32;
        let ok = GetTokenInformation(
            token,
            TokenElevation,
            Some(&mut elevation as *mut _ as *mut c_void),
            std::mem::size_of::<TOKEN_ELEVATION>() as u32,
            &mut len,
        )
        .is_ok();
        let _ = CloseHandle(token);
        ok && elevation.TokenIsElevated != 0
    }
}


/// «Windows 11 · 24H2 · x64»: номер сборки отличает 11 от 10, в названии из реестра у 11 до сих пор «10».
pub fn os_name() -> String {
    let key = r"SOFTWARE\Microsoft\Windows NT\CurrentVersion";
    let build: u32 = reg_string(key, "CurrentBuildNumber").and_then(|b| b.parse().ok()).unwrap_or(0);
    let name = if build >= 22000 { "Windows 11" } else if build > 0 { "Windows 10" } else { "Windows" };
    let arch = match std::env::consts::ARCH {
        "x86_64" => "x64",
        "aarch64" => "ARM64",
        other => other,
    };
    [Some(name.to_string()), reg_string(key, "DisplayVersion"), Some(arch.to_string())].into_iter().flatten().collect::<Vec<_>>().join(" · ")
}

/// MachineGuid — постоянный ID установки Windows: меняется только при переустановке системы.
pub fn machine_id() -> Option<Vec<u8>> {
    reg_string(r"SOFTWARE\Microsoft\Cryptography", "MachineGuid").map(String::into_bytes)
}

/// Для заголовков подписки: («Windows», «11 24H2»).
pub fn os_short() -> (String, String) {
    let key = r"SOFTWARE\Microsoft\Windows NT\CurrentVersion";
    let build: u32 = reg_string(key, "CurrentBuildNumber").and_then(|b| b.parse().ok()).unwrap_or(0);
    let major = if build >= 22000 { Some("11".to_string()) } else if build > 0 { Some("10".to_string()) } else { None };
    let version = [major, reg_string(key, "DisplayVersion")].into_iter().flatten().collect::<Vec<_>>().join(" ");
    ("Windows".into(), version)
}

/// Имя компьютера — им устройство и подписано в панели.
pub fn device_name() -> Option<String> {
    std::env::var("COMPUTERNAME").ok().filter(|s| !s.is_empty())
}

fn reg_string(key: &str, value: &str) -> Option<String> {
    use windows::Win32::Foundation::ERROR_SUCCESS;
    use windows::Win32::System::Registry::{RegGetValueW, HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ};
    let (k, v) = (wide(key), wide(value));
    let mut buf = [0u16; 256];
    let mut size = (buf.len() * 2) as u32;
    let rc = unsafe { RegGetValueW(HKEY_LOCAL_MACHINE, PCWSTR(k.as_ptr()), PCWSTR(v.as_ptr()), RRF_RT_REG_SZ, None, Some(buf.as_mut_ptr() as *mut c_void), Some(&mut size)) };
    if rc != ERROR_SUCCESS {
        return None;
    }
    let len = (size as usize / 2).saturating_sub(1).min(buf.len());
    Some(String::from_utf16_lossy(&buf[..len])).filter(|s| !s.is_empty())
}

/// Активный пользовательский сеанс (консольный или RDP), отличный от сеанса служб (0).
pub(crate) fn active_session() -> Option<u32> {
    use windows::Win32::System::RemoteDesktop::{
        WTSEnumerateSessionsW, WTSFreeMemory, WTSGetActiveConsoleSessionId, WTSActive, WTS_CURRENT_SERVER_HANDLE, WTS_SESSION_INFOW,
    };
    unsafe {
        let mut list: *mut WTS_SESSION_INFOW = std::ptr::null_mut();
        let mut count = 0u32;
        let mut found = None;
        if WTSEnumerateSessionsW(WTS_CURRENT_SERVER_HANDLE, 0, 1, &mut list, &mut count).is_ok() && !list.is_null() {
            found = std::slice::from_raw_parts(list, count as usize).iter().find(|s| s.State == WTSActive && s.SessionId != 0).map(|s| s.SessionId);
            WTSFreeMemory(list as *mut c_void);
        }
        found.or_else(|| Some(WTSGetActiveConsoleSessionId()).filter(|s| *s != u32::MAX && *s != 0))
    }
}

struct OwnedHandle(HANDLE);

impl Drop for OwnedHandle {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseHandle(self.0);
        }
    }
}

/// Разрешать чтение секретов по каналу процессам `SYSTEM` и повышенным администраторам,
/// а в пользовательском сеансе — только установленным `klick.exe` / `klick-setup.exe`
/// из папки установки (доступной на запись только администраторам) в активном сеансе.
pub(crate) fn is_trusted_pipe_client(pipe: &tokio::net::windows::named_pipe::NamedPipeServer) -> bool {
    use std::os::windows::io::AsRawHandle;
    use windows::Win32::System::Pipes::GetNamedPipeClientProcessId;
    use windows::Win32::System::Threading::{OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION};

    let mut pid = 0u32;
    let ok = unsafe { GetNamedPipeClientProcessId(HANDLE(pipe.as_raw_handle() as _), &mut pid) }.is_ok();
    if !ok || pid == 0 {
        return false;
    }
    let Ok(proc_handle) = (unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) }) else {
        return false;
    };
    let proc_handle = OwnedHandle(proc_handle);

    if is_elevated_admin_or_system(proc_handle.0) {
        return true;
    }

    let Some(client_session) = process_session_id(proc_handle.0) else {
        return false;
    };
    if client_session == 0 || active_session() != Some(client_session) {
        return false;
    }
    let Some(client_exe) = process_image_path(proc_handle.0) else {
        return false;
    };
    let Ok(service_exe) = std::env::current_exe() else {
        return false;
    };
    let Some(install_dir) = service_exe.parent() else {
        return false;
    };
    verify_trusted_client_path(&client_exe, install_dir) && is_admin_only_dir(install_dir)
}

fn query_token_buf(token: HANDLE, class: windows::Win32::Security::TOKEN_INFORMATION_CLASS) -> Option<(Vec<u64>, usize)> {
    use windows::Win32::Security::GetTokenInformation;
    let mut len = 0u32;
    let _ = unsafe { GetTokenInformation(token, class, None, 0, &mut len) };
    if len == 0 {
        return None;
    }
    let mut buf = vec![0u64; (len as usize).div_ceil(8)];
    let mut out_len = 0u32;
    unsafe { GetTokenInformation(token, class, Some(buf.as_mut_ptr() as *mut c_void), len, &mut out_len) }.ok()?;
    Some((buf, out_len as usize))
}

fn is_elevated_admin_or_system(proc_handle: HANDLE) -> bool {
    use windows::Win32::Security::{
        GetTokenInformation, IsWellKnownSid, TokenElevation, TokenGroups, TokenUser, WinBuiltinAdministratorsSid, WinLocalSystemSid,
        TOKEN_ELEVATION, TOKEN_GROUPS, TOKEN_QUERY, TOKEN_USER,
    };
    use windows::Win32::System::Threading::OpenProcessToken;
    const SE_GROUP_ENABLED: u32 = 0x0000_0004;
    const SE_GROUP_USE_FOR_DENY_ONLY: u32 = 0x0000_0010;

    unsafe {
        let mut token = HANDLE::default();
        if OpenProcessToken(proc_handle, TOKEN_QUERY, &mut token).is_err() {
            return false;
        }
        let token = OwnedHandle(token);

        if let Some((buf, len)) = query_token_buf(token.0, TokenUser) {
            if len >= std::mem::size_of::<TOKEN_USER>() {
                let tu = &*(buf.as_ptr() as *const TOKEN_USER);
                if !tu.User.Sid.is_invalid() && IsWellKnownSid(tu.User.Sid, WinLocalSystemSid).as_bool() {
                    return true;
                }
            }
        }

        let mut elevation = TOKEN_ELEVATION::default();
        let mut len = 0u32;
        if GetTokenInformation(
            token.0,
            TokenElevation,
            Some(&mut elevation as *mut _ as *mut c_void),
            std::mem::size_of::<TOKEN_ELEVATION>() as u32,
            &mut len,
        )
        .is_err()
            || elevation.TokenIsElevated == 0
        {
            return false;
        }

        let Some((buf, len)) = query_token_buf(token.0, TokenGroups) else {
            return false;
        };
        if len < std::mem::size_of::<TOKEN_GROUPS>() {
            return false;
        }
        let tg = &*(buf.as_ptr() as *const TOKEN_GROUPS);
        let groups = std::slice::from_raw_parts(tg.Groups.as_ptr(), tg.GroupCount as usize);
        groups.iter().any(|g| {
            (g.Attributes & SE_GROUP_ENABLED) != 0
                && (g.Attributes & SE_GROUP_USE_FOR_DENY_ONLY) == 0
                && !g.Sid.is_invalid()
                && IsWellKnownSid(g.Sid, WinBuiltinAdministratorsSid).as_bool()
        })
    }
}

fn process_session_id(proc_handle: HANDLE) -> Option<u32> {
    use windows::Win32::Security::{GetTokenInformation, TokenSessionId, TOKEN_QUERY};
    use windows::Win32::System::Threading::OpenProcessToken;
    unsafe {
        let mut token = HANDLE::default();
        OpenProcessToken(proc_handle, TOKEN_QUERY, &mut token).ok()?;
        let token = OwnedHandle(token);
        let mut session = 0u32;
        let mut len = 0u32;
        GetTokenInformation(token.0, TokenSessionId, Some(&mut session as *mut u32 as *mut c_void), std::mem::size_of::<u32>() as u32, &mut len).ok()?;
        Some(session)
    }
}

fn process_image_path(proc_handle: HANDLE) -> Option<std::path::PathBuf> {
    use windows::core::PWSTR;
    use windows::Win32::System::Threading::{QueryFullProcessImageNameW, PROCESS_NAME_WIN32};
    let mut buf = vec![0u16; 1024];
    let mut len = buf.len() as u32;
    unsafe {
        QueryFullProcessImageNameW(proc_handle, PROCESS_NAME_WIN32, PWSTR(buf.as_mut_ptr()), &mut len).ok()?;
    }
    Some(std::path::PathBuf::from(String::from_utf16_lossy(&buf[..len as usize])))
}

fn is_reparse_or_symlink(meta: &std::fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;
    use windows::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;
    meta.file_type().is_symlink() || (meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0) != 0
}

/// Проверяет, что исполняемый файл клиента — `klick.exe` или `klick-setup.exe` непосредственно в `install_dir`.
pub(crate) fn verify_trusted_client_path(client_exe: &std::path::Path, install_dir: &std::path::Path) -> bool {
    let Ok(dir_meta) = std::fs::symlink_metadata(install_dir) else { return false };
    if is_reparse_or_symlink(&dir_meta) || !dir_meta.is_dir() {
        return false;
    }
    let Ok(exe_meta) = std::fs::symlink_metadata(client_exe) else { return false };
    if is_reparse_or_symlink(&exe_meta) || !exe_meta.is_file() {
        return false;
    }
    let (Ok(dir_canon), Ok(exe_canon)) = (std::fs::canonicalize(install_dir), std::fs::canonicalize(client_exe)) else {
        return false;
    };
    let Some(parent) = exe_canon.parent() else { return false };
    if !parent.to_string_lossy().eq_ignore_ascii_case(&dir_canon.to_string_lossy()) {
        return false;
    }
    exe_canon
        .file_name()
        .and_then(|n| n.to_str())
        .is_some_and(|name| name.eq_ignore_ascii_case("klick.exe") || name.eq_ignore_ascii_case("klick-setup.exe"))
}

/// Проверяет, что в ACL папки нет прав на запись/изменение у непривилегированных субъектов.
pub(crate) fn is_admin_only_dir(dir: &std::path::Path) -> bool {
    use windows::Win32::Security::Authorization::{GetNamedSecurityInfoW, SE_FILE_OBJECT};
    use windows::Win32::Security::{
        GetAce, GetAclInformation, IsWellKnownSid, WinBuiltinAdministratorsSid, WinLocalSystemSid, ACCESS_ALLOWED_ACE, ACE_HEADER, ACL,
        ACL_SIZE_INFORMATION, AclSizeInformation, DACL_SECURITY_INFORMATION, OWNER_SECURITY_INFORMATION, PSID,
    };
    // FILE_WRITE_DATA | FILE_APPEND_DATA | FILE_WRITE_EA | FILE_DELETE_CHILD | FILE_WRITE_ATTRIBUTES
    // | DELETE | WRITE_DAC | WRITE_OWNER | GENERIC_ALL | GENERIC_WRITE
    const WRITE_BITS: u32 = 0x500D_0156;
    const ACCESS_ALLOWED_ACE_TYPE: u8 = 0;
    const INHERIT_ONLY_ACE: u8 = 0x08;

    let Ok(meta) = std::fs::symlink_metadata(dir) else { return false };
    if is_reparse_or_symlink(&meta) || !meta.is_dir() {
        return false;
    }
    let target = wide(&dir.to_string_lossy());
    let mut owner = PSID::default();
    let mut dacl: *mut ACL = std::ptr::null_mut();
    let mut sd = PSECURITY_DESCRIPTOR::default();
    let rc = unsafe {
        GetNamedSecurityInfoW(
            PCWSTR(target.as_ptr()),
            SE_FILE_OBJECT,
            OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION,
            Some(&mut owner),
            None,
            Some(&mut dacl),
            None,
            &mut sd,
        )
    };
    struct SdGuard(PSECURITY_DESCRIPTOR);
    impl Drop for SdGuard {
        fn drop(&mut self) {
            if !self.0 .0.is_null() {
                unsafe {
                    let _ = LocalFree(HLOCAL(self.0 .0));
                }
            }
        }
    }
    let _guard = SdGuard(sd);
    if rc.is_err() || owner.is_invalid() || dacl.is_null() {
        return false;
    }

    let is_trusted_sid = |sid: PSID| -> bool {
        if sid.is_invalid() {
            return false;
        }
        unsafe {
            if IsWellKnownSid(sid, WinLocalSystemSid).as_bool() || IsWellKnownSid(sid, WinBuiltinAdministratorsSid).as_bool() {
                return true;
            }
            // NT SERVICE\TrustedInstaller (владелец и право записи в Program Files).
            is_sid_str(sid, "S-1-5-80-956008885-3418522649-1831038044-1853292631-2271478464")
        }
    };

    if !is_trusted_sid(owner) {
        return false;
    }

    let mut size_info = ACL_SIZE_INFORMATION::default();
    let info_ok = unsafe {
        GetAclInformation(
            dacl,
            &mut size_info as *mut _ as *mut c_void,
            std::mem::size_of::<ACL_SIZE_INFORMATION>() as u32,
            AclSizeInformation,
        )
    }
    .is_ok();
    if !info_ok {
        return false;
    }

    for idx in 0..size_info.AceCount {
        let mut ace_ptr: *mut c_void = std::ptr::null_mut();
        if unsafe { GetAce(dacl, idx, &mut ace_ptr) }.is_err() || ace_ptr.is_null() {
            return false;
        }
        let header = unsafe { &*(ace_ptr as *const ACE_HEADER) };
        if (header.AceFlags & INHERIT_ONLY_ACE) != 0 {
            continue;
        }
        if header.AceType == ACCESS_ALLOWED_ACE_TYPE {
            let ace = unsafe { &*(ace_ptr as *const ACCESS_ALLOWED_ACE) };
            if (ace.Mask & WRITE_BITS) != 0 {
                let sid = PSID(std::ptr::addr_of!(ace.SidStart) as *mut c_void);
                if !is_trusted_sid(sid) {
                    return false;
                }
            }
        }
    }
    true
}

unsafe fn is_sid_str(sid: windows::Win32::Security::PSID, expected: &str) -> bool {
    use windows::Win32::Security::Authorization::ConvertStringSidToSidW;
    use windows::Win32::Security::EqualSid;
    let w = wide(expected);
    let mut target = windows::Win32::Security::PSID::default();
    if ConvertStringSidToSidW(PCWSTR(w.as_ptr()), &mut target).is_err() {
        return false;
    }
    let eq = EqualSid(sid, target).is_ok();
    let _ = LocalFree(HLOCAL(target.0));
    eq
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn trusted_client_path_accepts_only_installed_ui_and_setup() {
        let root = std::env::temp_dir().join(format!("klick-win-trust-{}", std::process::id()));
        let sub = root.join("sub");
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&sub).unwrap();
        let ui = root.join("klick.exe");
        let setup = root.join("klick-setup.exe");
        let cli = root.join("klick-cli.exe");
        let nested_ui = sub.join("klick.exe");
        for f in [&ui, &setup, &cli, &nested_ui] {
            std::fs::write(f, b"mz").unwrap();
        }
        assert!(verify_trusted_client_path(&ui, &root));
        assert!(verify_trusted_client_path(&setup, &root));
        assert!(!verify_trusted_client_path(&cli, &root));
        assert!(!verify_trusted_client_path(&nested_ui, &root));
        assert!(!verify_trusted_client_path(&sub.join("..").join("klick-cli.exe"), &root));
        assert!(!verify_trusted_client_path(&root.join("missing.exe"), &root));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn admin_only_dir_rejects_user_writable_temp_and_accepts_program_files() {
        let temp = std::env::temp_dir().join(format!("klick-win-acl-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&temp);
        std::fs::create_dir_all(&temp).unwrap();
        let grant = std::process::Command::new("icacls")
            .arg(&temp)
            .args(["/grant", "*S-1-5-32-545:(OI)(CI)M"])
            .output()
            .unwrap();
        assert!(grant.status.success(), "icacls grant failed: {}", String::from_utf8_lossy(&grant.stderr));
        assert!(!is_admin_only_dir(&temp));
        if restrict_to_admins(&temp).is_ok() {
            assert!(is_admin_only_dir(&temp));
        }
        let _ = std::fs::remove_dir_all(&temp);
        if let Some(pf) = std::env::var_os("ProgramFiles").map(std::path::PathBuf::from).filter(|p| p.is_dir()) {
            assert!(is_admin_only_dir(&pf));
        }
    }

    #[test]
    fn elevated_process_is_recognized_as_trusted_admin_or_system() {
        let me = unsafe { windows::Win32::System::Threading::GetCurrentProcess() };
        assert_eq!(is_elevated(), is_elevated_admin_or_system(me));
    }
}
