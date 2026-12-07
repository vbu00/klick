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
    pub(crate) address: IpAddr,
    pub(crate) port_start: u16,
    pub(crate) port_end: u16,
    pub(crate) protocol: u8,
}

#[derive(Default)]
struct RawProxy {
    kind: Option<String>,
    host: Option<String>,
    port: Option<u16>,
    ports: Option<String>,
    udp: Option<bool>,
}

/// Positively identify candidate endpoints. Unsupported endpoints cannot get
/// direct egress, including when a subscription changes behind a running core.
pub(crate) fn endpoints(body: &str) -> Vec<Endpoint> {
    use klick_core::sub::{detect_source, inspect_content, Content, SourceKind};
    let mut out = Vec::new();
    match inspect_content(body) {
        Content::ClashYaml => {
            let t = body.trim_start_matches('\u{feff}').trim_start();
            if t.starts_with('{') {
                if let Ok(v) = serde_json::from_str::<serde_json::Value>(t) {
                    if let Some(list) = v.get("proxies").and_then(|p| p.as_array()) {
                        for p in list {
                            push_value_proxy(p, &mut out);
                        }
                    }
                }
            } else {
                for p in yaml_proxies(t) {
                    push_raw_proxy(&p, &mut out);
                }
            }
        }
        Content::Converted(format, _) => {
            for p in klick_core::convert::proxies(body, format) {
                push_value_proxy(&p, &mut out);
            }
        }
        Content::Links(_) => collect_links(body, &mut out),
        Content::Base64Links(_) => {
            if let Some(decoded) = decode_base64_links(body) {
                collect_links(&decoded, &mut out);
            }
        }
        Content::Html | Content::Unknown => {}
    }
    fn collect_links(text: &str, out: &mut Vec<Endpoint>) {
        for line in text.lines().map(str::trim) {
            if detect_source(line) != Some(SourceKind::Link) {
                continue;
            }
            if is_hysteria_link(line) {
                if let Some(v) = klick_core::convert::hysteria_link(line) {
                    push_value_proxy(&v, out);
                    continue;
                }
            }
            for server in klick_core::sub::server_addrs(line) {
                let raw = RawProxy {
                    kind: Some(server.kind),
                    host: Some(server.host),
                    port: Some(server.port),
                    ports: None,
                    udp: None,
                };
                push_raw_proxy(&raw, out);
            }
        }
    }
    coalesce_endpoints(out)
}

fn coalesce_endpoints(mut result: Vec<Endpoint>) -> Vec<Endpoint> {
    result.sort_unstable();
    result.dedup();
    let mut merged: Vec<Endpoint> = Vec::with_capacity(result.len());
    for ep in result {
        if let Some(last) = merged.last_mut() {
            if last.address == ep.address && last.protocol == ep.protocol && ep.port_start <= last.port_end.saturating_add(1) {
                last.port_end = last.port_end.max(ep.port_end);
                continue;
            }
        }
        merged.push(ep);
    }
    merged
}

fn decode_base64_links(body: &str) -> Option<String> {
    use base64::Engine as _;
    let compact: String = body.chars().filter(|c| !c.is_whitespace()).collect();
    let decoded = base64::engine::general_purpose::STANDARD
        .decode(compact.as_bytes())
        .or_else(|_| base64::engine::general_purpose::STANDARD_NO_PAD.decode(compact.trim_end_matches('=').as_bytes()))
        .or_else(|_| base64::engine::general_purpose::URL_SAFE_NO_PAD.decode(compact.trim_end_matches('=').as_bytes()))
        .ok()?;
    String::from_utf8(decoded).ok()
}

fn is_hysteria_link(line: &str) -> bool {
    line.split_once("://").is_some_and(|(s, _)| ["hysteria", "hysteria2", "hy2"].iter().any(|h| s.eq_ignore_ascii_case(h)))
}

fn normalize_kind(kind: &str) -> String {
    match kind.trim().to_ascii_lowercase().as_str() {
        "hy2" | "hy2+realm" | "hysteria2+realm" => "hysteria2".into(),
        "wg" => "wireguard".into(),
        other => other.to_string(),
    }
}

fn push_value_proxy(v: &serde_json::Value, out: &mut Vec<Endpoint>) {
    let str_field = |k: &str| v.get(k).and_then(|x| x.as_str()).map(str::to_string);
    let port = v.get("port").and_then(|p| {
        p.as_u64()
            .and_then(|n| u16::try_from(n).ok())
            .or_else(|| p.as_str()?.trim().parse().ok())
    });
    let ports = v.get("ports").and_then(|p| match p {
        serde_json::Value::String(s) => Some(s.clone()),
        serde_json::Value::Number(n) => Some(n.to_string()),
        serde_json::Value::Array(arr) => {
            let parts: Vec<String> = arr
                .iter()
                .filter_map(|x| x.as_str().map(str::to_string).or_else(|| x.as_u64().map(|n| n.to_string())))
                .collect();
            (!parts.is_empty()).then(|| parts.join(","))
        }
        _ => None,
    });
    let udp = v.get("udp").and_then(|x| x.as_bool());
    let raw = RawProxy { kind: str_field("type"), host: str_field("server"), port, ports, udp };
    push_raw_proxy(&raw, out);
}

fn push_raw_proxy(raw: &RawProxy, out: &mut Vec<Endpoint>) {
    let Some(host) = raw.host.as_deref() else { return };
    let Ok(address) = host.trim().trim_matches(['[', ']']).parse::<IpAddr>() else { return };
    if address.is_loopback() || address.is_unspecified() || address.is_multicast() {
        return;
    }
    let Some(kind) = raw.kind.as_deref().map(normalize_kind) else { return };
    let port = raw.port.filter(|p| *p > 1);
    match kind.as_str() {
        "wireguard" | "tuic" => {
            if let Some(p) = port {
                add_port_range(out, address, p, p, UDP);
            }
        }
        "hysteria" | "hysteria2" => {
            if let Some(p) = port {
                add_port_range(out, address, p, p, UDP);
            }
            if let Some(spec) = raw.ports.as_deref() {
                for (low, high) in parse_port_ranges(spec) {
                    add_port_range(out, address, low, high, UDP);
                }
            }
        }
        "ss" => {
            if let Some(p) = port {
                add_port_range(out, address, p, p, TCP);
                if raw.udp != Some(false) {
                    add_port_range(out, address, p, p, UDP);
                }
            }
        }
        "socks5" | "http" | "vless" | "vmess" | "trojan" | "ssr" | "anytls" => {
            if let Some(p) = port {
                add_port_range(out, address, p, p, TCP);
            }
        }
        _ => {}
    }
}

fn parse_port_ranges(spec: &str) -> Vec<(u16, u16)> {
    let mut ranges = Vec::new();
    for part in spec.split(',') {
        let part = part.trim();
        if part.is_empty() {
            continue;
        }
        let normalized = part.replace(':', "-");
        let parsed = match normalized.split_once('-') {
            Some((a, b)) => match (a.trim().parse::<u16>(), b.trim().parse::<u16>()) {
                (Ok(low), Ok(high)) if low <= high => Some((low, high)),
                _ => None,
            },
            None => normalized.parse::<u16>().ok().map(|p| (p, p)),
        };
        if let Some((low, high)) = parsed {
            if high > 1 {
                ranges.push((low.max(2), high));
            }
        }
    }
    ranges
}

fn add_port_range(out: &mut Vec<Endpoint>, address: IpAddr, low: u16, high: u16, protocol: u8) {
    let mut cur = low.max(2);
    if cur > high {
        return;
    }
    for blocked in [53u16, 853u16] {
        if cur <= blocked && blocked <= high {
            if cur < blocked {
                out.push(Endpoint { address, port_start: cur, port_end: blocked - 1, protocol });
            }
            if blocked == u16::MAX {
                return;
            }
            cur = blocked + 1;
        }
    }
    if cur <= high {
        out.push(Endpoint { address, port_start: cur, port_end: high, protocol });
    }
}

fn yaml_proxies(body: &str) -> Vec<RawProxy> {
    let mut lines = body.lines();
    let Some(head) = lines.by_ref().find(|l| l.starts_with("proxies:")) else { return Vec::new() };
    let rest = head["proxies:".len()..].trim();
    if rest == "[]" || (!rest.is_empty() && !rest.starts_with('#')) {
        return Vec::new();
    }
    let mut out = Vec::new();
    let (mut dash, mut keys) = (None::<usize>, 0usize);
    let set_kv = |p: &mut RawProxy, k: &str, v: String| match k {
        "type" => p.kind = Some(v),
        "server" => p.host = Some(v),
        "port" => p.port = v.trim().parse().ok(),
        "ports" => p.ports = (!v.is_empty()).then_some(v),
        "udp" => {
            if v.eq_ignore_ascii_case("true") {
                p.udp = Some(true);
            } else if v.eq_ignore_ascii_case("false") {
                p.udp = Some(false);
            }
        }
        _ => {}
    };
    for l in lines {
        let t = l.trim_start();
        if t.is_empty() || t.starts_with('#') {
            continue;
        }
        let indent = l.len() - t.len();
        let is_item = t.starts_with("- ");
        if indent == 0 && !is_item && t != "-" {
            break;
        }
        if is_item && dash.map_or(true, |d| indent <= d) {
            dash = Some(indent);
            let item = t[2..].trim_start();
            keys = indent + (t.len() - item.len());
            let mut p = RawProxy::default();
            if item.starts_with('{') {
                for part in split_top(flow_inner(item)) {
                    if let Some((k, v)) = part.split_once(':') {
                        set_kv(&mut p, &unquote_yaml(k), unquote_yaml(v));
                    }
                }
            } else if let Some((k, v)) = item.split_once(':') {
                set_kv(&mut p, k.trim(), unquote_yaml(v));
            }
            out.push(p);
        } else if !is_item && indent == keys {
            if let (Some(p), Some((k, v))) = (out.last_mut(), t.split_once(':')) {
                set_kv(p, k.trim(), unquote_yaml(v));
            }
        }
    }
    out
}

fn flow_inner(item: &str) -> &str {
    let s = item.trim();
    let Some(rest) = s.strip_prefix('{') else { return s };
    let (mut depth, mut quote, mut escaped) = (1i32, None::<char>, false);
    for (i, c) in rest.char_indices() {
        if let Some(q) = quote {
            if escaped {
                escaped = false;
            } else if c == '\\' && q == '"' {
                escaped = true;
            } else if c == q {
                quote = None;
            }
            continue;
        }
        match c {
            '"' | '\'' => quote = Some(c),
            '{' => depth += 1,
            '}' => {
                depth -= 1;
                if depth == 0 {
                    return &rest[..i];
                }
            }
            _ => {}
        }
    }
    rest
}

fn split_top(s: &str) -> Vec<&str> {
    let (mut out, mut depth, mut quote, mut escaped, mut start) = (Vec::new(), 0i32, None::<char>, false, 0usize);
    for (i, c) in s.char_indices() {
        if let Some(q) = quote {
            if escaped {
                escaped = false;
            } else if c == '\\' && q == '"' {
                escaped = true;
            } else if c == q {
                quote = None;
            }
            continue;
        }
        match c {
            '"' | '\'' => quote = Some(c),
            '{' | '[' => depth += 1,
            '}' | ']' => depth -= 1,
            ',' if depth == 0 => {
                out.push(&s[start..i]);
                start = i + 1;
            }
            _ => {}
        }
    }
    out.push(&s[start..]);
    out
}

fn unquote_yaml(s: &str) -> String {
    let s = s.trim();
    match s.chars().next() {
        Some(q @ ('"' | '\'')) => {
            let mut out = String::new();
            let mut chars = s[1..].chars().peekable();
            while let Some(c) = chars.next() {
                match c {
                    '\\' if q == '"' => {
                        if let Some(other) = chars.next() {
                            out.push(other);
                        }
                    }
                    '\'' if q == '\'' && chars.peek() == Some(&'\'') => {
                        chars.next();
                        out.push('\'');
                    }
                    c if c == q => break,
                    c => out.push(c),
                }
            }
            out
        }
        _ => s.split(" #").next().unwrap_or("").trim().to_string(),
    }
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
                        let mut range = FWP_RANGE0::default();
                        let port_condition = if endpoint.port_start == endpoint.port_end {
                            short(FWPM_CONDITION_IP_REMOTE_PORT, endpoint.port_start)
                        } else {
                            range.valueLow = FWP_VALUE0 { r#type: FWP_UINT16, Anonymous: FWP_VALUE0_0 { uint16: endpoint.port_start } };
                            range.valueHigh = FWP_VALUE0 { r#type: FWP_UINT16, Anonymous: FWP_VALUE0_0 { uint16: endpoint.port_end } };
                            FWPM_FILTER_CONDITION0 {
                                fieldKey: FWPM_CONDITION_IP_REMOTE_PORT,
                                matchType: FWP_MATCH_RANGE,
                                conditionValue: FWP_CONDITION_VALUE0 {
                                    r#type: FWP_RANGE_TYPE,
                                    Anonymous: FWP_CONDITION_VALUE0_0 { rangeValue: &mut range },
                                },
                            }
                        };
                        ids.push(filter(
                            &self.wfp,
                            layer,
                            "Klick: VPN endpoint",
                            &mut [condition_app(app), user, address, protocol(endpoint.protocol), port_condition],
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
            Endpoint { address: "192.168.244.1".parse().unwrap(), port_start: 18080, port_end: 18080, protocol: TCP },
            Endpoint { address: "2001:db8::1".parse().unwrap(), port_start: 51820, port_end: 51820, protocol: UDP },
        ]);
    }

    #[test]
    fn pins_hysteria2_port_ranges_and_shadowsocks_udp() {
        let json_body = r#"{"proxies":[
            {"name":"hy2","type":"hysteria2","server":"203.0.113.10","port":443,"ports":"443,20000-30000"},
            {"name":"ss-udp","type":"ss","server":"203.0.113.20","port":8388,"udp":true},
            {"name":"ss-tcp-only","type":"ss","server":"203.0.113.21","port":8388,"udp":false}
        ]}"#;
        assert_eq!(endpoints(json_body), vec![
            Endpoint { address: "203.0.113.10".parse().unwrap(), port_start: 443, port_end: 443, protocol: UDP },
            Endpoint { address: "203.0.113.10".parse().unwrap(), port_start: 20000, port_end: 30000, protocol: UDP },
            Endpoint { address: "203.0.113.20".parse().unwrap(), port_start: 8388, port_end: 8388, protocol: TCP },
            Endpoint { address: "203.0.113.20".parse().unwrap(), port_start: 8388, port_end: 8388, protocol: UDP },
            Endpoint { address: "203.0.113.21".parse().unwrap(), port_start: 8388, port_end: 8388, protocol: TCP },
        ]);

        let yaml_body = "proxies:\n  - name: hy\n    type: hysteria2\n    server: 203.0.113.30\n    port: 443\n    ports: \"50-60,30000-30100\"\n  - {name: \"ss#1\", type: ss, server: 203.0.113.31, port: 9000, udp: true} # trailing comment\n";
        assert_eq!(endpoints(yaml_body), vec![
            Endpoint { address: "203.0.113.30".parse().unwrap(), port_start: 50, port_end: 52, protocol: UDP },
            Endpoint { address: "203.0.113.30".parse().unwrap(), port_start: 54, port_end: 60, protocol: UDP },
            Endpoint { address: "203.0.113.30".parse().unwrap(), port_start: 443, port_end: 443, protocol: UDP },
            Endpoint { address: "203.0.113.30".parse().unwrap(), port_start: 30000, port_end: 30100, protocol: UDP },
            Endpoint { address: "203.0.113.31".parse().unwrap(), port_start: 9000, port_end: 9000, protocol: TCP },
            Endpoint { address: "203.0.113.31".parse().unwrap(), port_start: 9000, port_end: 9000, protocol: UDP },
        ]);

        let links = "hy2://pw@203.0.113.40:443,20000-20010/?sni=example.com#h\nss://YWVzLTEyOC1nY206cHc@203.0.113.41:8388#s\n";
        assert_eq!(endpoints(links), vec![
            Endpoint { address: "203.0.113.40".parse().unwrap(), port_start: 443, port_end: 443, protocol: UDP },
            Endpoint { address: "203.0.113.40".parse().unwrap(), port_start: 20000, port_end: 20010, protocol: UDP },
            Endpoint { address: "203.0.113.41".parse().unwrap(), port_start: 8388, port_end: 8388, protocol: TCP },
            Endpoint { address: "203.0.113.41".parse().unwrap(), port_start: 8388, port_end: 8388, protocol: UDP },
        ]);
    }
}
