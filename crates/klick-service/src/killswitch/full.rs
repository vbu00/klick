//! The persistent policy denies traffic even when Klick is down. Exceptions for
//! the running core and its current TUN LUID belong to one dynamic WFP session.

use super::*;
use std::net::IpAddr;
use windows::Win32::Foundation::{LocalFree, HLOCAL};
use windows::Win32::Security::{Authorization::ConvertStringSecurityDescriptorToSecurityDescriptorW, PSECURITY_DESCRIPTOR};

const PROVIDER: GUID = GUID::from_u128(0x6b6c6963_6b00_4b53_9001_000000000001);
const SUBLAYER: GUID = GUID::from_u128(0x6b6c6963_6b00_4b53_9001_000000000002);
const BASE: u128 = 0x6b6c6963_6b00_4b53_9001_000000000100;
const STATIC_COUNT: u128 = 22;
const UDP: u8 = 17;
const TCP: u8 = 6;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct Endpoint {
    address: IpAddr,
    port: u16,
    protocol: u8,
}

/// Positively identify candidate endpoints. Unsupported endpoints cannot get
/// direct egress, including when a subscription changes behind a running core.
pub(crate) fn endpoints(body: &str) -> Vec<Endpoint> {
    let mut result: Vec<_> = klick_core::sub::server_addrs(body)
        .into_iter()
        .filter_map(|server| {
            let address: IpAddr = server.host.trim_matches(['[', ']']).parse().ok()?;
            if address.is_loopback() || address.is_unspecified() || address.is_multicast() || matches!(server.port, 53 | 853) {
                return None;
            }
            let protocol = match server.kind.as_str() {
                "wireguard" | "hysteria" | "hysteria2" | "tuic" => UDP,
                "socks5" | "http" | "vless" | "vmess" | "trojan" | "ss" | "ssr" | "anytls" => TCP,
                _ => return None,
            };
            Some(Endpoint { address, port: server.port, protocol })
        })
        .collect();
    result.sort_unstable();
    result.dedup();
    result
}

fn transaction<T>(wfp: &Wfp, operation: impl FnOnce() -> Result<T>) -> Result<T> {
    unsafe {
        check(FwpmTransactionBegin0(wfp.engine, 0), "FwpmTransactionBegin0")?;
        let result = operation().and_then(|value| {
            check(FwpmTransactionCommit0(wfp.engine), "FwpmTransactionCommit0")?;
            Ok(value)
        });
        if result.is_err() {
            let _ = FwpmTransactionAbort0(wfp.engine);
        }
        result
    }
}

fn filter(
    wfp: &Wfp,
    layer: GUID,
    title: &str,
    conditions: &mut [FWPM_FILTER_CONDITION0],
    action: FWP_ACTION_TYPE,
    persistent: Option<(u128, FWPM_FILTER_FLAGS)>,
) -> Result<u64> {
    let mut title = wide(title);
    let mut provider = PROVIDER;
    let mut entry = FWPM_FILTER0 {
        displayData: FWPM_DISPLAY_DATA0 { name: PWSTR(title.as_mut_ptr()), description: PWSTR::null() },
        providerKey: &mut provider,
        layerKey: layer,
        subLayerKey: SUBLAYER,
        weight: FWP_VALUE0 { r#type: FWP_UINT8, Anonymous: FWP_VALUE0_0 { uint8: if action == FWP_ACTION_PERMIT { 10 } else { 1 } } },
        numFilterConditions: conditions.len() as u32,
        filterCondition: if conditions.is_empty() { null_mut() } else { conditions.as_mut_ptr() },
        action: FWPM_ACTION0 { r#type: action, ..Default::default() },
        ..Default::default()
    };
    if let Some((index, flags)) = persistent {
        entry.filterKey = GUID::from_u128(BASE + index);
        entry.flags = flags;
    }
    let mut id = 0;
    check(unsafe { FwpmFilterAdd0(wfp.engine, &entry, None, Some(&mut id)) }, "FwpmFilterAdd0 (full Kill Switch)")?;
    Ok(id)
}

fn with_app<T>(exe: &Path, operation: impl FnOnce(*mut FWP_BYTE_BLOB) -> Result<T>) -> Result<T> {
    let path = wide(&exe.to_string_lossy());
    let mut app = null_mut();
    unsafe {
        check(FwpmGetAppIdFromFileName0(PCWSTR(path.as_ptr()), &mut app), "FwpmGetAppIdFromFileName0")?;
        let result = operation(app);
        FwpmFreeMemory0(&mut (app as *mut c_void));
        result
    }
}

fn with_system_user<T>(operation: impl FnOnce(FWPM_FILTER_CONDITION0) -> Result<T>) -> Result<T> {
    // CC is the low access bit (FWP_ACTRL_MATCH_FILTER). Only the
    // service account can use the direct exception, even with the same exe.
    let sddl = wide("D:(A;;CC;;;SY)");
    let mut descriptor = PSECURITY_DESCRIPTOR::default();
    let mut size = 0;
    unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorW(PCWSTR(sddl.as_ptr()), 1, &mut descriptor, Some(&mut size))?;
        let mut blob = FWP_BYTE_BLOB { size, data: descriptor.0.cast() };
        let result = operation(FWPM_FILTER_CONDITION0 {
            fieldKey: FWPM_CONDITION_ALE_USER_ID,
            matchType: FWP_MATCH_EQUAL,
            conditionValue: FWP_CONDITION_VALUE0 { r#type: FWP_SECURITY_DESCRIPTOR_TYPE, Anonymous: FWP_CONDITION_VALUE0_0 { sd: &mut blob } },
        });
        let _ = LocalFree(HLOCAL(descriptor.0));
        result
    }
}

fn protocol(value: u8) -> FWPM_FILTER_CONDITION0 {
    FWPM_FILTER_CONDITION0 {
        fieldKey: FWPM_CONDITION_IP_PROTOCOL,
        matchType: FWP_MATCH_EQUAL,
        conditionValue: FWP_CONDITION_VALUE0 { r#type: FWP_UINT8, Anonymous: FWP_CONDITION_VALUE0_0 { uint8: value } },
    }
}

fn short(field: GUID, value: u16) -> FWPM_FILTER_CONDITION0 {
    FWPM_FILTER_CONDITION0 {
        fieldKey: field,
        matchType: FWP_MATCH_EQUAL,
        conditionValue: FWP_CONDITION_VALUE0 { r#type: FWP_UINT16, Anonymous: FWP_CONDITION_VALUE0_0 { uint16: value } },
    }
}

const FILTER_NOT_FOUND: u32 = 0x8032_0003;
const PROVIDER_NOT_FOUND: u32 = 0x8032_0005;
const SUBLAYER_NOT_FOUND: u32 = 0x8032_0007;

fn delete_static(wfp: &Wfp) -> Result<()> {
    for index in 0..STATIC_COUNT {
        let rc = unsafe { FwpmFilterDeleteByKey0(wfp.engine, &GUID::from_u128(BASE + index)) };
        if rc != FILTER_NOT_FOUND {
            check(rc, "FwpmFilterDeleteByKey0 (full Kill Switch)")?;
        }
    }
    Ok(())
}

pub fn cleanup_installation() -> Result<()> {
    clear()?;
    let paths = crate::paths::Paths::production()?;
    let mut settings = crate::storage::load_settings(&paths);
    if settings.full_kill_switch {
        settings.full_kill_switch = false;
        crate::storage::save_settings(&paths, &settings)?;
    }
    Ok(())
}

pub fn clear() -> Result<()> {
    let wfp = Wfp::open()?;
    transaction(&wfp, || {
        delete_static(&wfp)?;
        unsafe {
            let rc = FwpmSubLayerDeleteByKey0(wfp.engine, &SUBLAYER);
            if rc != SUBLAYER_NOT_FOUND {
                check(rc, "FwpmSubLayerDeleteByKey0 (full Kill Switch)")?;
            }
            let rc = FwpmProviderDeleteByKey0(wfp.engine, &PROVIDER);
            if rc != PROVIDER_NOT_FOUND {
                check(rc, "FwpmProviderDeleteByKey0 (full Kill Switch)")?;
            }
        }
        Ok(())
    })
}

pub(crate) fn present() -> Result<bool> {
    let wfp = Wfp::open()?;
    let mut entry = null_mut();
    let rc = unsafe { FwpmSubLayerGetByKey0(wfp.engine, &SUBLAYER, &mut entry) };
    if rc == SUBLAYER_NOT_FOUND {
        return Ok(false);
    }
    check(rc, "FwpmSubLayerGetByKey0 (full Kill Switch)")?;
    unsafe { FwpmFreeMemory0(&mut (entry as *mut c_void)) };
    Ok(true)
}

pub(crate) fn installed() -> Result<bool> {
    let wfp = Wfp::open()?;
    for index in 0..STATIC_COUNT {
        let mut entry = null_mut();
        let rc = unsafe { FwpmFilterGetByKey0(wfp.engine, &GUID::from_u128(BASE + index), &mut entry) };
        if rc == FILTER_NOT_FOUND {
            return Ok(false);
        }
        check(rc, "FwpmFilterGetByKey0 (full Kill Switch)")?;
        unsafe { FwpmFreeMemory0(&mut (entry as *mut c_void)) };
    }
    Ok(true)
}

pub(crate) fn install() -> Result<()> {
    let wfp = Wfp::open()?;
    let mut title = wide("kl!ck Full Kill Switch");
    let display = FWPM_DISPLAY_DATA0 { name: PWSTR(title.as_mut_ptr()), description: PWSTR::null() };
    let mut provider = PROVIDER;
    transaction(&wfp, || {
        let entry = FWPM_PROVIDER0 { providerKey: PROVIDER, displayData: display, flags: FWPM_PROVIDER_FLAG_PERSISTENT, ..Default::default() };
        let rc = unsafe { FwpmProviderAdd0(wfp.engine, &entry, None) };
        if rc != FWP_E_ALREADY_EXISTS {
            check(rc, "FwpmProviderAdd0 (full Kill Switch)")?;
        }
        let entry = FWPM_SUBLAYER0 {
            subLayerKey: SUBLAYER,
            displayData: display,
            flags: FWPM_SUBLAYER_FLAG_PERSISTENT,
            providerKey: &mut provider,
            weight: 0x8001,
            ..Default::default()
        };
        let rc = unsafe { FwpmSubLayerAdd0(wfp.engine, &entry, None) };
        if rc != FWP_E_ALREADY_EXISTS {
            check(rc, "FwpmSubLayerAdd0 (full Kill Switch)")?;
        }
        delete_static(&wfp)?;
        let system = std::env::var_os("SystemRoot").context("SystemRoot")?;
        let svchost = PathBuf::from(system).join("System32").join("svchost.exe");
        with_app(&svchost, |svchost| {
            let mut index = 0;
            for (i, layer) in layers().into_iter().enumerate() {
                let v6 = i % 2 == 1;
                let (local, remote) = if v6 { (546, 547) } else { (68, 67) };
                let mut add = |title, conditions: &mut [_], action| {
                    let result = filter(&wfp, layer, title, conditions, action, Some((index, FWPM_FILTER_FLAG_PERSISTENT)));
                    index += 1;
                    result
                };
                add("Klick: full block", &mut [], FWP_ACTION_BLOCK)?;
                add("Klick: loopback", &mut [condition_loopback()], FWP_ACTION_PERMIT)?;
                add("Klick: DHCP", &mut [condition_app(svchost), protocol(UDP), short(FWPM_CONDITION_IP_LOCAL_PORT, local), short(FWPM_CONDITION_IP_REMOTE_PORT, remote)], FWP_ACTION_PERMIT)?;
                if v6 {
                    // Router/neighbor discovery is link-local protocol traffic
                    // with hop limit 255 enforced by the Windows IPv6 stack.
                    for kind in 133..=136 {
                        add("Klick: IPv6 neighbor discovery", &mut [protocol(58), short(FWPM_CONDITION_IP_LOCAL_PORT, kind)], FWP_ACTION_PERMIT)?;
                    }
                }
            }
            for layer in [FWPM_LAYER_OUTBOUND_IPPACKET_V4, FWPM_LAYER_OUTBOUND_IPPACKET_V6] {
                filter(&wfp, layer, "Klick: block at boot", &mut [], FWP_ACTION_BLOCK, Some((index, FWPM_FILTER_FLAG_BOOTTIME)))?;
                index += 1;
            }
            debug_assert_eq!(index, STATIC_COUNT);
            Ok(())
        })
    })
}

pub(crate) struct Runtime {
    wfp: Wfp,
    ids: Vec<u64>,
}

impl Runtime {
    pub(crate) fn open() -> Result<Self> {
        let mut engine = HANDLE::default();
        let session = FWPM_SESSION0 { flags: FWPM_SESSION_FLAG_DYNAMIC, ..Default::default() };
        check(unsafe { FwpmEngineOpen0(PCWSTR::null(), RPC_C_AUTHN_WINNT, None, Some(&session), &mut engine) }, "FwpmEngineOpen0 (full Kill Switch)")?;
        Ok(Self { wfp: Wfp { engine }, ids: Vec::new() })
    }

    pub(crate) fn set(&mut self, exe: &Path, peers: &[Endpoint], tun: Option<u64>) -> Result<()> {
        self.ids = transaction(&self.wfp, || {
            for id in &self.ids {
                check(unsafe { FwpmFilterDeleteById0(self.wfp.engine, *id) }, "FwpmFilterDeleteById0 (full Kill Switch)")?;
            }
            with_app(exe, |app| with_system_user(|user| {
                let mut ids = Vec::new();
                for (i, layer) in layers().into_iter().enumerate() {
                    if let Some(mut luid) = tun {
                        ids.push(filter(&self.wfp, layer, "Klick: VPN adapter", &mut [condition_interface(&mut luid)], FWP_ACTION_PERMIT, None)?);
                    }
                    for endpoint in peers.iter().filter(|e| e.address.is_ipv6() == (i % 2 == 1)) {
                        let mut v4 = FWP_V4_ADDR_AND_MASK::default();
                        let mut v6 = FWP_V6_ADDR_AND_MASK::default();
                        let address = match endpoint.address {
                            IpAddr::V4(ip) => {
                                v4.addr = u32::from(ip);
                                v4.mask = u32::MAX;
                                condition_v4(&mut v4)
                            }
                            IpAddr::V6(ip) => {
                                v6.addr = ip.octets();
                                v6.prefixLength = 128;
                                condition_v6(&mut v6)
                            }
                        };
                        ids.push(filter(
                            &self.wfp,
                            layer,
                            "Klick: VPN endpoint",
                            &mut [condition_app(app), user, address, protocol(endpoint.protocol), short(FWPM_CONDITION_IP_REMOTE_PORT, endpoint.port)],
                            FWP_ACTION_PERMIT,
                            None,
                        )?);
                    }
                }
                Ok(ids)
            }))
        })?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pins_only_supported_numeric_endpoints() {
        let body = r#"{"proxies":[
            {"name":"lab","type":"socks5","server":"192.168.244.1","port":18080},
            {"name":"udp","type":"wireguard","server":"2001:db8::1","port":51820},
            {"name":"domain","type":"vless","server":"vpn.example","port":443},
            {"name":"local","type":"vless","server":"127.0.0.1","port":443}
        ]}"#;
        assert_eq!(endpoints(body), vec![
            Endpoint { address: "192.168.244.1".parse().unwrap(), port: 18080, protocol: TCP },
            Endpoint { address: "2001:db8::1".parse().unwrap(), port: 51820, protocol: UDP },
        ]);
    }
}
