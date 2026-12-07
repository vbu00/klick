//! Канал управления: строка JSON на сообщение, запросы по очереди, события — после `subscribe`.
//! Windows — именованный канал, macOS — Unix-сокет.

use crate::engine::EngineHandle;
use klick_proto::{Command, ErrorInfo, Event, Request, ServerMsg};
use serde_json::Value;
use tokio::io::{AsyncBufRead, AsyncBufReadExt, AsyncRead, AsyncWrite, AsyncWriteExt, BufReader};
use tokio::sync::{broadcast, mpsc};
#[cfg(windows)]
use {
    crate::win::PipeSecurity,
    tokio::net::windows::named_pipe::{NamedPipeServer, ServerOptions},
};

/// Ограничение длины одной строки IPC: защищает службу от исчерпания памяти клиентом.
const MAX_IPC_LINE: usize = 1024 * 1024;

/// `secure` — рабочая служба: доступ только системе, администраторам и вошедшим пользователям.
/// Для разработки канал создаётся с правами по умолчанию (владелец — текущий пользователь).
#[cfg(windows)]
pub async fn serve(name: String, secure: bool, engine: EngineHandle) -> anyhow::Result<()> {
    let mut security = if secure { Some(PipeSecurity::interactive_users()?) } else { None };
    let mut server = create(&name, true, &mut security)?;
    tracing::info!("канал управления {name}");
    loop {
        server.connect().await?;
        let client = server;
        server = create(&name, false, &mut security)?;
        let trusted = if secure { crate::win::is_trusted_pipe_client(&client) } else { true };
        tokio::spawn(handle(client, engine.clone(), trusted));
    }
}

#[cfg(windows)]
fn create(name: &str, first: bool, security: &mut Option<Box<PipeSecurity>>) -> std::io::Result<NamedPipeServer> {
    let mut opts = ServerOptions::new();
    opts.first_pipe_instance(first).reject_remote_clients(true);
    match security {
        Some(s) => unsafe { opts.create_with_security_attributes_raw(name, s.as_ptr()) },
        None => opts.create(name),
    }
}

/// macOS: Unix-сокет. `secure` — рабочая служба: сокет root:staff 0660, то есть доступ у root
/// и у всех, кто входит в Mac (обычные пользователи состоят в группе staff). В `/var/run` файлы
/// создаёт только root, поэтому подменить службу другая программа не может.
/// Для разработки под sudo сокет открыт всем, иначе — только владельцу.
#[cfg(unix)]
pub async fn serve(name: String, secure: bool, engine: EngineHandle) -> anyhow::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    use std::path::Path;
    let path = Path::new(&name);
    if path.exists() {
        if tokio::net::UnixStream::connect(path).await.is_ok() {
            anyhow::bail!("служба уже запущена: {name} отвечает");
        }
        std::fs::remove_file(path)?;
    }
    let listener = tokio::net::UnixListener::bind(path)?;
    if secure {
        #[cfg(target_os = "macos")]
        const STAFF: u32 = 20;
        #[cfg(target_os = "macos")]
        {
            std::os::unix::fs::chown(path, Some(0), Some(STAFF))?;
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o660))?;
        }
        #[cfg(not(target_os = "macos"))]
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o666))?;
    } else if crate::sys::is_elevated() {
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o666))?;
    }
    tracing::info!("канал управления {name}");
    loop {
        let (stream, _) = listener.accept().await?;
        tokio::spawn(handle(stream, engine.clone(), true));
    }
}

fn is_secret_command(cmd: &Command) -> bool {
    matches!(cmd, Command::ConnectionLink { .. } | Command::Connections | Command::Failures)
}

fn redact_page_url(value: &mut Value) {
    match value {
        Value::Object(map) => {
            map.remove("page_url");
            for v in map.values_mut() {
                redact_page_url(v);
            }
        }
        Value::Array(items) => {
            for v in items {
                redact_page_url(v);
            }
        }
        _ => {}
    }
}

pub(crate) fn redact_event(mut ev: Event) -> Event {
    if let Event::State { ref mut state } = ev {
        if let Some(conn) = state.connection.as_mut() {
            if let Some(info) = conn.info.as_mut() {
                info.page_url = None;
            }
        }
    }
    ev
}

#[derive(Debug, PartialEq, Eq)]
enum LineRead {
    Line(String),
    TooLong,
    InvalidUtf8,
    Eof,
}

async fn read_line_capped<R: AsyncBufRead + Unpin>(reader: &mut R, max_bytes: usize) -> std::io::Result<LineRead> {
    let mut out = Vec::new();
    loop {
        let buf = reader.fill_buf().await?;
        if buf.is_empty() {
            if out.is_empty() {
                return Ok(LineRead::Eof);
            }
            break;
        }
        if let Some(pos) = buf.iter().position(|&b| b == b'\n') {
            let take = pos + 1;
            if out.len() + take > max_bytes {
                reader.consume(take);
                return Ok(LineRead::TooLong);
            }
            out.extend_from_slice(&buf[..pos]);
            reader.consume(take);
            break;
        }
        let len = buf.len();
        if out.len() + len > max_bytes {
            reader.consume(len);
            return Ok(LineRead::TooLong);
        }
        out.extend_from_slice(buf);
        reader.consume(len);
    }
    if out.ends_with(b"\r") {
        out.pop();
    }
    Ok(match String::from_utf8(out) {
        Ok(line) => LineRead::Line(line),
        Err(_) => LineRead::InvalidUtf8,
    })
}

async fn handle<S: AsyncRead + AsyncWrite + Send + 'static>(pipe: S, engine: EngineHandle, trusted: bool) {
    let (read, mut write) = tokio::io::split(pipe);
    let (out_tx, mut out_rx) = mpsc::channel::<String>(512);
    let writer = tokio::spawn(async move {
        while let Some(line) = out_rx.recv().await {
            if write.write_all(line.as_bytes()).await.is_err() || write.write_all(b"\n").await.is_err() {
                break;
            }
        }
    });

    let mut reader = BufReader::new(read);
    let mut forward: Option<tokio::task::JoinHandle<()>> = None;
    loop {
        let line = match read_line_capped(&mut reader, MAX_IPC_LINE).await {
            Ok(LineRead::Line(line)) => line,
            Ok(LineRead::TooLong) => {
                if let Ok(text) = serde_json::to_string(&ServerMsg::err(0, ErrorInfo::new("proto.bad_request"))) {
                    let _ = out_tx.send(text).await;
                }
                break;
            }
            Ok(LineRead::InvalidUtf8) => {
                if let Ok(text) = serde_json::to_string(&ServerMsg::err(0, ErrorInfo::new("proto.bad_request"))) {
                    if out_tx.send(text).await.is_err() {
                        break;
                    }
                }
                continue;
            }
            Ok(LineRead::Eof) | Err(_) => break,
        };
        if line.trim().is_empty() {
            continue;
        }
        let msg = match serde_json::from_str::<Request>(&line) {
            Ok(req) => {
                if !trusted && is_secret_command(&req.cmd) {
                    ServerMsg::err(req.id, ErrorInfo::new("service.unauthorized"))
                } else {
                    if req.cmd == Command::Subscribe && forward.is_none() {
                        // Окно слушает события службы. По этой строке проверки узнают, что окно запустилось
                        // и уже на связи: на новой машине WebView2 стартует секунды.
                        tracing::info!("подключилось окно kl!ck (или klick-cli watch)");
                        let mut rx = engine.events.subscribe();
                        let tx = out_tx.clone();
                        forward = Some(tokio::spawn(async move {
                            loop {
                                match rx.recv().await {
                                    Ok(ev) => {
                                        let ev = if trusted { ev } else { redact_event(ev) };
                                        let Ok(text) = serde_json::to_string(&ServerMsg::Event(ev)) else { continue };
                                        if tx.send(text).await.is_err() {
                                            break;
                                        }
                                    }
                                    Err(broadcast::error::RecvError::Lagged(_)) => continue,
                                    Err(broadcast::error::RecvError::Closed) => break,
                                }
                            }
                        }));
                    }
                    let result = if req.cmd == Command::IpCheck { engine.ip_check().await } else { engine.call(req.cmd).await };
                    match result {
                        Ok(mut data) => {
                            if !trusted {
                                redact_page_url(&mut data);
                            }
                            ServerMsg::ok(req.id, data)
                        }
                        Err(e) => ServerMsg::err(req.id, e),
                    }
                }
            }
            Err(_) => ServerMsg::err(0, ErrorInfo::new("proto.bad_request")),
        };
        let Ok(text) = serde_json::to_string(&msg) else { continue };
        if out_tx.send(text).await.is_err() {
            break;
        }
    }
    if let Some(f) = forward {
        f.abort();
    }
    drop(out_tx);
    let _ = writer.await;
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::Msg;
    use klick_core::{Connection, ConnectionKind, Settings, SubInfo};
    use klick_proto::{ConnectionView, StateView};
    use serde_json::json;
    use tokio::io::AsyncWriteExt;

    fn test_engine() -> (EngineHandle, tokio::task::JoinHandle<()>) {
        let (tx, mut rx) = mpsc::channel::<Msg>(16);
        let (events, _) = broadcast::channel::<Event>(16);
        let handle = EngineHandle::new_for_test(tx, events.clone());
        let ev_tx = events;
        let task = tokio::spawn(async move {
            let sub_info = SubInfo { page_url: Some("https://secret.example/sub/token".into()), ..SubInfo::default() };
            let state = StateView {
                connection: Some(ConnectionView {
                    id: "c1".into(),
                    name: "Sub".into(),
                    info: Some(sub_info.clone()),
                    probe_share: false,
                    probe_last: None,
                }),
                ..StateView::default()
            };
            while let Some(msg) = rx.recv().await {
                if let Msg::Cmd(cmd, reply) = msg {
                    let res = match cmd {
                        Command::ConnectionLink { .. } => Ok(json!("https://secret.example/link")),
                        Command::Connections => Ok(json!([{"host": "secret.site", "route": "vpn", "rule": "Match", "network": "tcp", "upload": 0, "download": 0}])),
                        Command::Failures => Ok(json!([{"host": "failed.site", "route": "vpn", "error": "timeout", "at": 1}])),
                        Command::Status | Command::Subscribe => {
                            let _ = ev_tx.send(Event::State { state: state.clone() });
                            Ok(serde_json::to_value(&state).unwrap())
                        }
                        Command::Settings => {
                            let mut s = Settings::default();
                            s.connections.push(Connection {
                                id: "c1".into(),
                                name: "Sub".into(),
                                kind: ConnectionKind::Subscription,
                                info: Some(sub_info.clone()),
                                updated_at: None,
                                update_interval_hours: None,
                                selected_server: None,
                                probe_share: false,
                            });
                            Ok(serde_json::to_value(&s).unwrap())
                        }
                        Command::Disconnect => Ok(serde_json::to_value(&StateView::default()).unwrap()),
                        _ => Err(ErrorInfo::new("unsupported")),
                    };
                    let _ = reply.send(res);
                }
            }
        });
        (handle, task)
    }

    #[tokio::test]
    async fn read_line_capped_enforces_limit_without_unbounded_buffering() {
        let mut reader = BufReader::new(std::io::Cursor::new(b"hello\r\nworld\n".to_vec()));
        assert_eq!(read_line_capped(&mut reader, 16).await.unwrap(), LineRead::Line("hello".into()));
        assert_eq!(read_line_capped(&mut reader, 16).await.unwrap(), LineRead::Line("world".into()));
        assert_eq!(read_line_capped(&mut reader, 16).await.unwrap(), LineRead::Eof);

        let oversized = vec![b'a'; 100];
        let mut reader = BufReader::new(std::io::Cursor::new(oversized));
        assert_eq!(read_line_capped(&mut reader, 32).await.unwrap(), LineRead::TooLong);
    }

    #[tokio::test]
    async fn untrusted_caller_cannot_read_secrets_or_page_url() {
        let (engine, task) = test_engine();
        let (client, server) = tokio::io::duplex(64 * 1024);
        let h = tokio::spawn(handle(server, engine, false));

        let (r, mut w) = tokio::io::split(client);
        let mut lines = BufReader::new(r).lines();

        for (id, line) in [
            (1, r#"{"id":1,"cmd":"connection_link","args":{"id":"c1"}}"#),
            (2, r#"{"id":2,"cmd":"connections"}"#),
            (3, r#"{"id":3,"cmd":"failures"}"#),
            (4, r#"{"id":4,"cmd":"status"}"#),
            (5, r#"{"id":5,"cmd":"settings"}"#),
            (6, r#"{"id":6,"cmd":"subscribe"}"#),
            (7, r#"{"id":7,"cmd":"disconnect"}"#),
        ] {
            w.write_all(format!("{line}\n").as_bytes()).await.unwrap();
            let mut got_res = None;
            let mut got_event = false;
            while let Ok(Some(resp)) = lines.next_line().await {
                let v: Value = serde_json::from_str(&resp).unwrap();
                if v["t"] == "event" {
                    assert!(!resp.contains("secret.example"), "event leaked page_url: {resp}");
                    got_event = true;
                    if got_res.is_some() {
                        break;
                    }
                    continue;
                }
                if v["id"] == id {
                    got_res = Some(v);
                    if id != 6 || got_event {
                        break;
                    }
                }
            }
            let v = got_res.unwrap();
            if id <= 3 {
                assert_eq!(v["ok"], false);
                assert_eq!(v["error"]["code"], "service.unauthorized");
            } else {
                assert_eq!(v["ok"], true, "non-secret cmd {id} failed: {v}");
                assert!(!v.to_string().contains("secret.example"), "cmd {id} leaked page_url: {v}");
            }
            if id == 6 {
                assert!(got_event);
            }
        }
        w.shutdown().await.unwrap();
        drop(lines);
        drop(w);
        let _ = h.await;
        task.abort();
    }

    #[tokio::test]
    async fn trusted_caller_keeps_secrets_and_page_url_including_events() {
        let (engine, task) = test_engine();
        let (client, server) = tokio::io::duplex(64 * 1024);
        let h = tokio::spawn(handle(server, engine, true));

        let (r, mut w) = tokio::io::split(client);
        let mut lines = BufReader::new(r).lines();

        for (id, line) in [
            (1, r#"{"id":1,"cmd":"connection_link","args":{"id":"c1"}}"#),
            (2, r#"{"id":2,"cmd":"connections"}"#),
            (3, r#"{"id":3,"cmd":"failures"}"#),
            (4, r#"{"id":4,"cmd":"settings"}"#),
            (5, r#"{"id":5,"cmd":"subscribe"}"#),
        ] {
            w.write_all(format!("{line}\n").as_bytes()).await.unwrap();
            let mut got_res = None;
            let mut got_event = false;
            while let Ok(Some(resp)) = lines.next_line().await {
                let v: Value = serde_json::from_str(&resp).unwrap();
                if v["t"] == "event" {
                    assert!(resp.contains("secret.example"), "trusted UI event must preserve page_url: {resp}");
                    got_event = true;
                    if got_res.is_some() {
                        break;
                    }
                    continue;
                }
                if v["id"] == id {
                    got_res = Some(v);
                    if id != 5 || got_event {
                        break;
                    }
                }
            }
            let v = got_res.unwrap();
            assert_eq!(v["ok"], true);
            if id == 1 || id == 4 || id == 5 {
                assert!(v.to_string().contains("secret.example"));
            }
            if id == 5 {
                assert!(got_event);
            }
        }
        w.shutdown().await.unwrap();
        drop(lines);
        drop(w);
        let _ = h.await;
        task.abort();
    }

    #[tokio::test]
    async fn oversized_ipc_line_is_rejected_and_closes_connection() {
        let (engine, task) = test_engine();
        let (client, server) = tokio::io::duplex(2 * 1024 * 1024);
        let h = tokio::spawn(handle(server, engine, true));

        let (r, mut w) = tokio::io::split(client);
        let mut payload = vec![b'x'; MAX_IPC_LINE + 16];
        payload.push(b'\n');
        w.write_all(&payload).await.unwrap();

        let mut lines = BufReader::new(r).lines();
        let resp = lines.next_line().await.unwrap().unwrap();
        let v: Value = serde_json::from_str(&resp).unwrap();
        assert_eq!(v["ok"], false);
        assert_eq!(v["error"]["code"], "proto.bad_request");
        assert!(lines.next_line().await.unwrap().is_none());

        drop(w);
        let _ = h.await;
        task.abort();
    }
}
