//! Скачивание подписок. Ядро само за ними не ходит: служба качает, проверяет и кладёт файл.

use klick_core::sub::{self, Content, Unusable};
use klick_core::SubInfo;
use klick_proto::ErrorInfo;
use reqwest::Url;
use serde_json::json;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

/// Так панели вроде Remnawave и Marzban отдают конфиг в формате mihomo.
pub const USER_AGENT: &str = "mihomo/1.19.33";
/// Подписка — десятки килобайт; больше — не подписка, а память службы не резиновая.
const BODY_LIMIT: usize = 16 << 20;
const MAX_REDIRECTS: usize = 10;

fn is_http_url(url: &Url) -> bool {
    matches!(url.scheme(), "http" | "https") && url.host_str().is_some()
}

fn is_same_origin(a: &Url, b: &Url) -> bool {
    let oa = a.origin();
    let ob = b.origin();
    oa.is_tuple() && oa == ob
}

pub struct Fetched {
    pub body: String,
    pub info: Option<SubInfo>,
    pub title: Option<String>,
    pub interval_hours: Option<u32>,
    pub content: Content,
}

/// Срок, трафик, объявление и интервал из ответа, серверы которого взять нельзя (отказ панели).
pub struct Refusal {
    pub info: Option<SubInfo>,
    pub interval_hours: Option<u32>,
}

/// Ошибка скачивания. Если панель отказала ответом-заглушкой, в `refusal` лежит то, что из него можно сохранить:
/// старый файл серверов при этом не трогаем, а срок, трафик и «заходить раз в час» запоминаем.
pub struct FetchError {
    pub error: ErrorInfo,
    pub refusal: Option<Refusal>,
}

impl From<ErrorInfo> for FetchError {
    fn from(error: ErrorInfo) -> Self {
        Self { error, refusal: None }
    }
}

impl From<FetchError> for ErrorInfo {
    fn from(e: FetchError) -> Self {
        e.error
    }
}

/// `via_port` — служебный вход ядра, если VPN включён; иначе напрямую, мимо любых прокси.
pub async fn fetch(url: &str, via_port: Option<u16>) -> Result<Fetched, FetchError> {
    let target = sub::fetch_url(url);
    let initial_url = Url::parse(&target).map_err(|_| ErrorInfo::with("sub.fetch_failed", json!({ "reason": "bad_url" })))?;
    if !is_http_url(&initial_url) {
        return Err(ErrorInfo::with("sub.fetch_failed", json!({ "reason": "bad_url" })).into());
    }
    let redirects = Arc::new(AtomicUsize::new(0));
    let policy_redirects = Arc::clone(&redirects);
    let policy = reqwest::redirect::Policy::custom(move |attempt| {
        if !is_http_url(attempt.url()) {
            return attempt.error("unsupported redirect scheme");
        }
        if policy_redirects.load(Ordering::Relaxed) >= MAX_REDIRECTS {
            return attempt.error("too many redirects");
        }
        let same_origin = attempt.previous().first().is_some_and(|prev| is_same_origin(prev, attempt.url()));
        if same_origin {
            policy_redirects.fetch_add(1, Ordering::Relaxed);
            attempt.follow()
        } else {
            // Кросс-оригин редирект обрабатываем вручную, чтобы не отправлять X-HWID / X-Device-* на другой origin.
            attempt.stop()
        }
    });
    let mut builder = reqwest::Client::builder()
        .user_agent(USER_AGENT)
        .redirect(policy)
        .timeout(Duration::from_secs(20))
        .connect_timeout(Duration::from_secs(10));
    builder = match via_port {
        Some(port) => builder.proxy(reqwest::Proxy::all(format!("http://127.0.0.1:{port}")).map_err(|_| ErrorInfo::new("sub.fetch_failed"))?),
        None => builder.no_proxy(),
    };
    let client = builder.build().map_err(|_| ErrorInfo::new("sub.fetch_failed"))?;
    let mut current_url = initial_url;
    let mut send_device_headers = true;
    let mut res = loop {
        let mut req = client.get(current_url.as_str());
        if send_device_headers {
            for (name, value) in crate::hwid::headers(current_url.as_str()) {
                req = req.header(name, value);
            }
        }
        let res = req.send().await.map_err(|e| {
            tracing::warn!("подписка не скачалась: {}", without_url(&e));
            ErrorInfo::with("sub.fetch_failed", json!({ "reason": if e.is_timeout() { "timeout" } else if e.is_connect() { "connect" } else { "other" } }))
        })?;
        if !res.status().is_redirection() {
            break res;
        }
        if redirects.fetch_add(1, Ordering::Relaxed) >= MAX_REDIRECTS {
            return Err(ErrorInfo::with("sub.fetch_failed", json!({ "reason": "too_many_redirects" })).into());
        }
        let Some(loc) = res.headers().get(reqwest::header::LOCATION).and_then(|v| v.to_str().ok()) else {
            break res;
        };
        let next = res.url().join(loc).map_err(|_| ErrorInfo::with("sub.fetch_failed", json!({ "reason": "bad_url" })))?;
        if !is_http_url(&next) {
            return Err(ErrorInfo::with("sub.fetch_failed", json!({ "reason": "bad_url" })).into());
        }
        if !is_same_origin(res.url(), &next) {
            send_device_headers = false;
        }
        current_url = next;
    };
    let status = res.status();
    if !status.is_success() {
        return Err(ErrorInfo::with("sub.http_status", json!({ "status": status.as_u16() })).into());
    }
    // Значения заголовков читаем как UTF-8: панели присылают и сырой русский текст.
    let header = |name: &str| res.headers().get(name).and_then(|v| String::from_utf8(v.as_bytes().to_vec()).ok());
    let mut info = header("subscription-userinfo").and_then(|h| sub::parse_userinfo(&h));
    let announce = header("announce").and_then(|h| sub::parse_announce(&h));
    let support_url = header("support-url").and_then(|h| sub::parse_https_link(&h));
    let page_url = header("profile-web-page-url").and_then(|h| sub::parse_https_link(&h));
    let probe_report = header("probe-report").and_then(|h| parse_probe_report(&h));
    if announce.is_some() || support_url.is_some() || page_url.is_some() || probe_report.is_some() {
        let i = info.get_or_insert_with(SubInfo::default);
        (i.announce, i.support_url, i.page_url, i.probe_report) = (announce.clone(), support_url, page_url, probe_report);
    }
    let interval_hours = header("profile-update-interval").and_then(|h| sub::parse_update_interval(&h));
    let title = header("profile-title")
        .and_then(|h| sub::parse_title(&h))
        .or_else(|| header("content-disposition").and_then(|h| sub::filename_from_disposition(&h)));
    let raw = read_body_capped(&mut res, BODY_LIMIT).await?;
    let body = String::from_utf8_lossy(&raw).into_owned();
    let content = match check(&body) {
        Ok(c) => c,
        Err(mut error) if error.code == "sub.refused" => {
            // Имени у заглушки нет — причиной станет объявление панели.
            if error.params.get("reason").is_none() {
                if let Some(a) = announce.as_deref().map(sub::sanitize_reason).filter(|a| !a.is_empty()) {
                    error.params = json!({ "reason": a });
                }
            }
            return Err(FetchError { error, refusal: Some(Refusal { info, interval_hours }) });
        }
        Err(error) => return Err(error.into()),
    };
    // sing-box, Xray и прочее — в серверы mihomo: ядро читает файл серверов только в своём формате.
    let body = sub::provider_body(&body, content);
    Ok(Fetched { body, info, title, interval_hours, content })
}

async fn read_body_capped(res: &mut reqwest::Response, limit: usize) -> Result<Vec<u8>, FetchError> {
    if res.content_length().is_some_and(|len| len > limit as u64) {
        return Err(ErrorInfo::with("sub.fetch_failed", json!({ "reason": "too_large" })).into());
    }
    let mut raw = Vec::new();
    while let Some(chunk) = res.chunk().await.map_err(|_| ErrorInfo::new("sub.fetch_failed"))? {
        if raw.len().saturating_add(chunk.len()) > limit {
            return Err(ErrorInfo::with("sub.fetch_failed", json!({ "reason": "too_large" })).into());
        }
        raw.extend_from_slice(&chunk);
    }
    Ok(raw)
}

fn parse_probe_report(header: &str) -> Option<u32> {
    header.trim().parse::<u32>().ok().filter(|version| *version > 0)
}

/// Адрес отправки строится только из ссылки той подписки, которая включила отчёты.
pub fn report_url(sub_url: &str) -> Option<String> {
    let mut url = Url::parse(&sub::fetch_url(sub_url)).ok()?;
    if url.scheme() != "https" || url.host_str().is_none() || !url.username().is_empty() || url.password().is_some() {
        return None;
    }
    url.set_query(None);
    url.set_fragment(None);
    url.path_segments_mut().ok()?.pop_if_empty().push("probe");
    Some(url.to_string())
}

/// Что внутри: подходит ли это ядру. Ответ без настоящих серверов отвергаем, чтобы он не стёр рабочий список.
pub fn check(body: &str) -> Result<Content, ErrorInfo> {
    let content = match sub::inspect_content(body) {
        Content::Html => return Err(ErrorInfo::new("sub.not_subscription")),
        Content::Unknown if body.trim().is_empty() => return Err(ErrorInfo::new("sub.no_servers")),
        Content::Unknown => return Err(ErrorInfo::new("sub.unknown_format")),
        other => other,
    };
    match sub::unusable(body, content) {
        None => Ok(content),
        Some(Unusable::NoServers) => Err(ErrorInfo::new("sub.no_servers")),
        Some(Unusable::Placeholder(Some(reason))) => Err(ErrorInfo::with("sub.refused", json!({ "reason": reason }))),
        Some(Unusable::Placeholder(None)) => Err(ErrorInfo::new("sub.refused")),
    }
}

/// Текст ошибки без ссылки: ссылка подписки — секрет и в журнал не попадает.
fn without_url(e: &reqwest::Error) -> String {
    let mut text = e.to_string();
    if let Some(url) = e.url() {
        text = text.replace(url.as_str(), "<подписка>");
    }
    text
}

#[cfg(test)]
mod tests {
    use super::{fetch, is_http_url, is_same_origin, parse_probe_report, report_url, BODY_LIMIT};
    use reqwest::Url;
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
    use tokio::net::TcpListener;

    async fn read_http_request(stream: &mut tokio::net::TcpStream) -> String {
        let mut reader = BufReader::new(stream);
        let mut out = String::new();
        let mut line = String::new();
        loop {
            line.clear();
            if reader.read_line(&mut line).await.unwrap_or(0) == 0 || line == "\r\n" {
                break;
            }
            out.push_str(&line);
        }
        out
    }

    #[test]
    fn report_url_uses_only_subscription_path() {
        assert_eq!(report_url("https://panel.example/pre/token?format=x#top").as_deref(), Some("https://panel.example/pre/token/probe"));
        assert_eq!(report_url("https://panel.example/pre/token/").as_deref(), Some("https://panel.example/pre/token/probe"));
        assert_eq!(report_url("ssconf://panel.example/pre/key?format=x").as_deref(), Some("https://panel.example/pre/key/probe"));
        assert_eq!(report_url("http://panel.example/pre/token"), None);
        assert_eq!(report_url("https://user:pass@panel.example/pre/token"), None);
    }

    #[test]
    fn panel_report_version_is_bounded_to_positive_numbers() {
        assert_eq!(parse_probe_report(" 1 "), Some(1));
        assert_eq!(parse_probe_report("0"), None);
        assert_eq!(parse_probe_report("v1"), None);
    }

    #[test]
    fn origin_and_scheme_helpers() {
        let a = Url::parse("http://192.168.1.10:18082/sub").unwrap();
        let same = Url::parse("http://192.168.1.10:18082/other").unwrap();
        let diff_port = Url::parse("http://192.168.1.10:18083/sub").unwrap();
        let diff_scheme = Url::parse("https://192.168.1.10:18082/sub").unwrap();
        assert!(is_http_url(&a));
        assert!(is_same_origin(&a, &same));
        assert!(!is_same_origin(&a, &diff_port));
        assert!(!is_same_origin(&a, &diff_scheme));
        assert!(!is_http_url(&Url::parse("file:///etc/passwd").unwrap()));
        assert!(!is_http_url(&Url::parse("ftp://example.com/sub").unwrap()));
    }

    #[tokio::test]
    async fn fetch_rejects_non_http_schemes() {
        for bad in ["file:///etc/passwd", "ftp://example.com/sub", "javascript:alert(1)"] {
            let err = fetch(bad, None).await.err().expect("non-http scheme must fail");
            assert_eq!(err.error.code, "sub.fetch_failed");
        }
    }

    #[tokio::test]
    async fn cross_origin_redirect_strips_device_headers() {
        let dest = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let dest_addr = dest.local_addr().unwrap();
        let dest_task = tokio::spawn(async move {
            let (mut stream, _) = dest.accept().await.unwrap();
            let req = read_http_request(&mut stream).await;
            let body = "vless://11111111-1111-1111-1111-111111111111@203.0.113.1:443#node\n";
            let resp = format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
            stream.write_all(resp.as_bytes()).await.unwrap();
            req
        });

        let origin = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin_addr = origin.local_addr().unwrap();
        let origin_task = tokio::spawn(async move {
            let (mut stream, _) = origin.accept().await.unwrap();
            let req = read_http_request(&mut stream).await;
            let resp = format!("HTTP/1.1 302 Found\r\nLocation: http://{dest_addr}/collect\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
            stream.write_all(resp.as_bytes()).await.unwrap();
            req
        });

        let fetched = fetch(&format!("http://{origin_addr}/sub"), None).await.unwrap_or_else(|e| panic!("fetch failed: {:?}", e.error));
        assert!(fetched.body.contains("203.0.113.1:443"));
        let _origin_req = origin_task.await.unwrap();
        let dest_req = dest_task.await.unwrap().to_ascii_lowercase();
        assert!(!dest_req.contains("x-hwid:"), "X-HWID leaked cross-origin: {dest_req}");
        assert!(!dest_req.contains("x-device-"), "X-Device-* leaked cross-origin: {dest_req}");
        assert!(!dest_req.contains("x-ver-os:"), "X-Ver-OS leaked cross-origin: {dest_req}");
    }

    #[tokio::test]
    async fn cross_origin_redirect_to_non_http_is_blocked() {
        let origin = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin_addr = origin.local_addr().unwrap();
        let origin_task = tokio::spawn(async move {
            let (mut stream, _) = origin.accept().await.unwrap();
            let _ = read_http_request(&mut stream).await;
            let resp = "HTTP/1.1 302 Found\r\nLocation: file:///C:/Windows/win.ini\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
            stream.write_all(resp.as_bytes()).await.unwrap();
        });

        let err = fetch(&format!("http://{origin_addr}/sub"), None).await.err().expect("file:// redirect must fail");
        assert_eq!(err.error.code, "sub.fetch_failed");
        origin_task.await.unwrap();
    }

    #[tokio::test]
    async fn fetch_rejects_oversized_response() {
        let origin = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin_addr = origin.local_addr().unwrap();
        let origin_task = tokio::spawn(async move {
            let (mut stream, _) = origin.accept().await.unwrap();
            let _ = read_http_request(&mut stream).await;
            let resp = format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", BODY_LIMIT + 1);
            let _ = stream.write_all(resp.as_bytes()).await;
        });

        let err = fetch(&format!("http://{origin_addr}/sub"), None).await.err().expect("oversized response must fail");
        assert_eq!(err.error.code, "sub.fetch_failed");
        assert_eq!(err.error.params.get("reason").and_then(|v| v.as_str()), Some("too_large"));
        origin_task.await.unwrap();
    }
}
