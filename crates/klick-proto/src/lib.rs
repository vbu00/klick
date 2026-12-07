//! Канал управления: окно (или утилита) ↔ служба.
//!
//! Одно сообщение — одна строка JSON. Окно присылает намерения, служба отвечает и
//! шлёт события. Служба не присылает человеческих фраз: только коды и параметры,
//! переводит интерфейс.

use klick_core::probe::ProbeVerdict;
use klick_core::{Appearance, ExitAction, Mode, Route, Routing, Rule, ServerDownPolicy, SubInfo, TunOptions};
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Канал рабочей службы.
pub const PIPE: &str = r"\\.\pipe\klick";
/// Канал службы, запущенной для разработки в консоли.
pub const PIPE_DEV: &str = r"\\.\pipe\klick-dev";
/// macOS: Unix-сокет рабочей службы. Создавать файлы в `/var/run` может только root,
/// поэтому подменить службу обычная программа не может.
pub const SOCKET: &str = "/var/run/klick.sock";
/// macOS: сокет службы, запущенной для разработки в консоли.
pub const SOCKET_DEV: &str = "/tmp/klick-dev.sock";

/// Канал управления рабочей службы на этой системе.
pub const CONTROL: &str = if cfg!(windows) { PIPE } else { SOCKET };
/// Канал управления службы для разработки на этой системе.
pub const CONTROL_DEV: &str = if cfg!(windows) { PIPE_DEV } else { SOCKET_DEV };

/// Сообщение от окна.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Request {
    pub id: u64,
    #[serde(flatten)]
    pub cmd: Command,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "cmd", content = "args", rename_all = "snake_case")]
pub enum Command {
    /// Снимок состояния.
    Status,
    /// Получать события по этому соединению.
    Subscribe,
    Connect,
    Disconnect,
    SetMode { mode: Mode },
    SetRouting { routing: Routing },
    /// Ссылка на подписку или одиночная ссылка.
    AddConnection { source: String, name: Option<String> },
    /// Подключение с этой ссылкой, если она уже добавлена (`ConnectionView` или `null`): ссылка
    /// `klick://add` на уже добавленную подписку открывает её, а не заводит вторую.
    FindConnection { source: String },
    /// Содержимое файла конфигурации: окно читает файл само, служба пути от пользователя не открывает.
    ImportFile { file_name: String, content: String },
    RefreshConnection { id: String },
    RemoveConnection { id: String },
    /// Своё название подключения: видно только в kl!ck.
    RenameConnection { id: String, name: String },
    /// Ссылка подписки или одиночная ссылка — для «Скопировать ссылку». У файла ссылки нет.
    ConnectionLink { id: String },
    SelectConnection { id: String },
    /// Серверы активного подключения.
    Servers,
    /// Серверы любого подключения — посмотреть, не переключаясь на него.
    ConnectionServers { id: String },
    /// Замерить скорость через текущий сервер (VPN должен быть включён).
    SpeedTest,
    SelectServer { name: String },
    /// Проверить задержку всех серверов активного подключения.
    TestLatency,
    /// Проверить серверы активного подключения напрямую.
    Probe,
    /// Разрешить или запретить отправку результата панели подписки.
    ProbeShare { id: String, enabled: bool },
    /// Задержка текущего сервера, пока VPN работает: `{ "delay": мс | null }`.
    Delay,
    ListAdd { position: Routing, rule: Rule },
    ListRemove { position: Routing, index: usize },
    ListSetRoute { position: Routing, index: usize, route: Route },
    /// Тумблер правила: выключенное остаётся в списке, но не работает.
    ListSetEnabled { position: Routing, index: usize, enabled: bool },
    KillSwitchSet { enabled: bool },
    FullKillSwitchSet { enabled: bool },
    /// Папка программы или путь к её exe: служба сама найдёт папку установки.
    KillSwitchAdd { folder: String },
    KillSwitchRemove { folder: String },
    /// Свой переключатель у программы в списке.
    KillSwitchProgram { folder: String, enabled: bool },
    /// Программы Kill Switch и сколько exe в каждой папке нашлось: 0 — программа не найдена.
    KillSwitchStatus,
    /// Окно запустилось после входа в систему: вернуть VPN, если он был включён и включено «Восстанавливать подключение».
    Resume,
    /// Версии, порт, папка данных, система — для «О приложении» и «Продвинутых».
    About,
    /// Local timeline of VPN state changes.
    ConnectionJournal,
    /// Журнал службы: последние записи, без адресов сайтов.
    Log,
    LogClear,
    /// «Скопировать отчёт»: текст для поддержки, без ссылок и адресов сайтов.
    Report,
    /// Есть ли новая версия на GitHub.
    CheckUpdate,
    /// Скачать новую версию, проверить подпись и поставить без окна; окно закроется и откроется снова.
    InstallUpdate,
    /// Настройки поведения: меняются только переданные поля.
    SetPreferences { prefs: Preferences },
    /// «Как вас видят сайты»: IP, страна, провайдер через VPN и напрямую, проверка утечек.
    IpCheck,
    /// «Сейчас в сети»: открытые соединения.
    Connections,
    /// «Не открывается?»: недавние неудачные соединения.
    Failures,
    /// Соседи на компьютере: zapret, GoodbyeDPI, другие VPN.
    Neighbors,
    /// Все настройки целиком (без секретов).
    Settings,
    /// Каталог сервисов для списков: имена, домены, подсети.
    Catalog,
    /// Программы с открытыми соединениями — для выбора в список и в Kill Switch.
    Programs,
    /// Понятные названия программ по папкам правил: описание главного exe.
    ProgramNames { folders: Vec<String> },
}

/// Программа Kill Switch с тем, что нашлось на диске.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct KsProgramView {
    pub folder: String,
    pub enabled: bool,
    /// Сколько exe в папке; 0 — папки нет или программа удалена.
    pub exes: u32,
    /// Режим системного прокси: программа пыталась выйти в сеть мимо прокси kl!ck, и Kill Switch её
    /// не пустил — она не использует системный прокси, ей нужен режим VPN (TUN).
    #[serde(default)]
    pub no_proxy: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AboutView {
    pub version: String,
    /// Версия ядра, например `v1.19.31`; `None`, если ядро не ответило.
    pub core_version: Option<String>,
    pub mixed_port: u16,
    pub data_dir: String,
    /// «Windows 11 · 24H2 · x64», «macOS 15.1 Sequoia · Apple Silicon».
    pub os: String,
    /// Служба для разработки.
    pub dev: bool,
}

/// Запись журнала службы.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ConnectionJournalEntry {
    pub at: i64,
    pub kind: String,
    pub full_kill_switch_active: bool,
    pub elapsed_ms: Option<u64>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LogLine {
    /// Миллисекунды Unix.
    pub at: i64,
    /// `error`, `warn`, `info`, `debug`.
    pub level: String,
    pub text: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct UpdateView {
    pub current: String,
    /// Последняя версия на GitHub; `None`, если выпусков нет.
    pub latest: Option<String>,
    pub url: Option<String>,
    pub newer: bool,
    /// Ставится в один клик (`InstallUpdate`): Windows и выпуск подписан владельцем.
    /// Иначе — скачать по `url` вручную.
    #[serde(default)]
    pub installable: bool,
}

/// Программа из «Запущено сейчас».
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProgramView {
    /// Описание из exe, иначе имя файла.
    pub name: String,
    pub path: String,
    /// Папка, которую займёт правило; `None`, если программа лежит в общей папке вроде «Загрузок».
    pub folder: Option<String>,
    /// Сколько соединений у программы открыто сейчас.
    pub connections: u32,
}

/// Одна колонка блока «Как вас видят сайты».
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct IpColumn {
    pub ipv4: Option<String>,
    pub ipv6: Option<String>,
    pub country: Option<String>,
    pub country_code: Option<String>,
    /// Примерный: базы геолокации ошибаются.
    pub city: Option<String>,
    #[serde(default)]
    pub region: Option<String>,
    pub provider: Option<String>,
    pub asn: Option<u32>,
    #[serde(default)]
    pub net_type: Option<String>,
    /// Обратное DNS-имя адреса.
    pub reverse_dns: Option<String>,
    /// «Сайты могут понять, что это VPN»: по базе одного сервиса, у других может отличаться.
    pub vpn_detected: Option<bool>,
    pub datacenter: Option<bool>,
    /// Код ошибки, если колонку проверить не удалось.
    pub error: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct IpReport {
    /// `None`, когда VPN выключен.
    pub via_vpn: Option<IpColumn>,
    pub direct: IpColumn,
    /// Уходит ли IPv6 мимо туннеля. Проверяется только в режиме VPN (TUN) при «Всё через VPN».
    pub ipv6_leak: Option<bool>,
    /// Отвечает ли на DNS-запросы программ сам kl!ck. Проверяется только в режиме VPN (TUN).
    pub dns_protected: Option<bool>,
    pub checked_at: i64,
}

/// Соединение из «Сейчас в сети».
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ConnView {
    pub host: String,
    pub process: Option<String>,
    /// Полный путь к исполняемому файлу: из него окно делает правило для программы.
    #[serde(default)]
    pub process_path: Option<String>,
    /// `vpn`, `direct` или `block`.
    pub route: String,
    /// Какое правило сработало: `Match`, `RuleSet`, `ProcessPathRegex`…
    pub rule: String,
    pub network: String,
    pub upload: u64,
    pub download: u64,
}

/// Сосед на компьютере, который перехватывает тот же трафик.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct NeighborView {
    /// `dpi_bypass`, `vpn`, `proxy_core`, `vpn_adapter`, `windivert`, `browser_proxy`.
    pub kind: String,
    /// `zapret`, `GoodbyeDPI`, `WireGuard`, имя адаптера, «Touch VPN в Chrome»…
    pub name: String,
    /// Мешает ли режиму VPN (TUN).
    pub conflicts_with_tun: bool,
    /// Мешает ли режиму «Системный прокси»: браузер берёт прокси у расширения, а не у Windows.
    #[serde(default)]
    pub conflicts_with_proxy: bool,
}

/// Неудачное соединение из «Не открывается?».
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FailureView {
    pub host: String,
    pub route: String,
    pub error: String,
    pub at: i64,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Preferences {
    pub browser_vpn: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tun_options: Option<TunOptions>,
    /// «Заблокированное в РФ — через VPN» в положении «Только выбранное».
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub blocked_preset: Option<bool>,
    /// «.ru и .рф напрямую» в положении «Всё через VPN».
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ru_domains: Option<bool>,
    /// «Российские IP напрямую» в положении «Всё через VPN».
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ru_ips: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub on_server_down: Option<ServerDownPolicy>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub restore_on_logon: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auto_update: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notify: Option<bool>,
    /// «Серверы по странам» — вид списка серверов в окне.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub servers_by_country: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub appearance: Option<Appearance>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub on_exit: Option<ExitAction>,
    /// `ru` или `en`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub language: Option<String>,
}

/// Сообщение от службы.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "t", rename_all = "snake_case")]
pub enum ServerMsg {
    Res {
        id: u64,
        ok: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        data: Option<Value>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error: Option<ErrorInfo>,
    },
    Event(Event),
}

impl ServerMsg {
    pub fn ok(id: u64, data: Value) -> Self {
        ServerMsg::Res { id, ok: true, data: Some(data), error: None }
    }

    pub fn err(id: u64, error: ErrorInfo) -> Self {
        ServerMsg::Res { id, ok: false, data: None, error: Some(error) }
    }
}

/// Ошибка кодом: `sub.download_failed`, `core.start_failed`, `input.bad_domain`…
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ErrorInfo {
    pub code: String,
    #[serde(default, skip_serializing_if = "Value::is_null")]
    pub params: Value,
}

impl ErrorInfo {
    pub fn new(code: impl Into<String>) -> Self {
        Self { code: code.into(), params: Value::Null }
    }

    pub fn with(code: impl Into<String>, params: Value) -> Self {
        Self { code: code.into(), params }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "ev", rename_all = "snake_case")]
pub enum Event {
    State { state: StateView },
    /// Скорость, байт в секунду.
    Traffic { up: u64, down: u64 },
    /// Уведомление кодом: `vpn.down`, `vpn.restored`, `server.switched`…
    Notice {
        code: String,
        #[serde(default, skip_serializing_if = "Value::is_null")]
        params: Value,
    },
    /// Окну: включить системный прокси для текущего пользователя.
    ProxyApply { host: String, port: u16, bypass: Vec<String> },
    /// Окну: снять системный прокси.
    ProxyClear,
    /// Настройки изменились — в любом окне или из консоли: окна перечитывают их, иначе главное
    /// окно и окно трея показывают разное.
    Settings,
    /// Задержку серверов подключения измерили (в любом окне): окна перечитывают список серверов.
    Servers { connection: String },
    /// Ход обновления в один клик: `stage` — `download` (скачано `got` из `total` байт), `verify`, `install`.
    UpdateProgress { stage: String, got: u64, total: u64 },
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VpnState {
    #[default]
    Off,
    Connecting,
    Connected,
    Reconnecting,
    ServerDown,
    Error,
}

/// Всё, что нужно окну и трею, чтобы нарисовать состояние.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct StateView {
    pub vpn: VpnState,
    pub mode: Mode,
    pub routing: Routing,
    pub kill_switch: bool,
    #[serde(default)]
    pub full_kill_switch_active: bool,
    pub connection: Option<ConnectionView>,
    pub server: Option<String>,
    /// Когда подключились, секунды Unix.
    pub since: Option<i64>,
    /// «Переподключаюсь… 2 из 3».
    pub attempt: Option<(u8, u8)>,
    /// Код ошибки, если `vpn = error`.
    pub error: Option<String>,
    /// Каким должен быть системный прокси пользователя сейчас; `None` — снят.
    /// Окно сверяет с ним реестр при каждом состоянии: так пропущенное событие ничего не ломает.
    #[serde(default)]
    pub system_proxy: Option<SystemProxy>,
    /// Вышла новая версия, и её можно поставить в один клик — номер версии.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub update: Option<String>,
}

/// Системный прокси, который ставит kl!ck: на Windows — окно (у каждого пользователя свой),
/// на macOS — служба (настройки сети там общие и требуют прав администратора).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SystemProxy {
    pub host: String,
    pub port: u16,
    /// Куда ходить мимо прокси: `localhost`, `192.168.*`, `<local>`.
    pub bypass: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ConnectionView {
    pub id: String,
    pub name: String,
    pub info: Option<SubInfo>,
    #[serde(default)]
    pub probe_share: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub probe_last: Option<ProbeLast>,
}

/// Сеть, через которую запускалась проверка. Адреса и город сюда не входят.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProbeNetwork {
    pub vpn: bool,
    pub direct_checked: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub asn: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub operator: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub country: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub region: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub net_type: Option<String>,
}

/// Краткий итог для окна и CLI.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProbeReport {
    pub network: ProbeNetwork,
    pub servers: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shared: Option<String>,
}

/// Последняя локальная проверка подключения.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProbeLast {
    pub checked_at: i64,
    pub report: ProbeReport,
}

/// Результат проверки сервера. Адрес нужен только службе для отчёта панели.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ServerProbe {
    pub verdict: ProbeVerdict,
    pub flaky: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tcp_ok: Option<u8>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tcp_tries: Option<u8>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tcp_ms: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delay_ms: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dl_bytes: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dl_stalled: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dns: Option<String>,
    #[serde(skip)]
    pub host: String,
    #[serde(skip)]
    pub port: u16,
}

/// Сервер из списка.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ServerView {
    pub name: String,
    /// Протокол: vless, hysteria2, trojan…
    pub kind: String,
    /// Задержка через сервер в миллисекундах; `None` — не проверяли или нет ответа.
    pub delay: Option<u32>,
    pub selected: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub probe: Option<ServerProbe>,
    /// Скачивание через сервер по последнему замеру скорости, Мбит/с.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub speed: Option<f32>,
}

/// Итог «Проверить скорость»: Мбит/с скачивания и отдачи через сервер; `None` — не получилось.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SpeedView {
    pub server: Option<String>,
    pub down: Option<f32>,
    pub up: Option<f32>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use klick_core::Target;

    #[test]
    fn request_wire_format() {
        let r = Request { id: 7, cmd: Command::SetMode { mode: Mode::SysProxy } };
        let s = serde_json::to_string(&r).unwrap();
        assert_eq!(s, r#"{"id":7,"cmd":"set_mode","args":{"mode":"sys_proxy"}}"#);
        assert_eq!(serde_json::from_str::<Request>(&s).unwrap(), r);
        let status: Request = serde_json::from_str(r#"{"id":1,"cmd":"status"}"#).unwrap();
        assert_eq!(status.cmd, Command::Status);
        let programs: Request = serde_json::from_str(r#"{"id":2,"cmd":"programs"}"#).unwrap();
        assert_eq!(programs.cmd, Command::Programs);
    }

    #[test]
    fn rule_in_request() {
        let r = Request {
            id: 2,
            cmd: Command::ListAdd {
                position: Routing::Selected,
                rule: Rule { target: Target::Domain("claude.ai".into()), route: Route::Vpn, enabled: true },
            },
        };
        let s = serde_json::to_string(&r).unwrap();
        assert!(s.contains(r#""target":{"kind":"domain","value":"claude.ai"}"#), "{s}");
        assert_eq!(serde_json::from_str::<Request>(&s).unwrap(), r);
    }

    #[test]
    fn server_messages() {
        let e = ServerMsg::Event(Event::Traffic { up: 1, down: 2 });
        assert_eq!(serde_json::to_string(&e).unwrap(), r#"{"t":"event","ev":"traffic","up":1,"down":2}"#);
        let err = ServerMsg::err(3, ErrorInfo::new("core.start_failed"));
        assert_eq!(serde_json::to_string(&err).unwrap(), r#"{"t":"res","id":3,"ok":false,"error":{"code":"core.start_failed"}}"#);
    }

    #[test]
    fn probe_wire_types_never_serialize_server_addresses() {
        let command = Request { id: 1, cmd: Command::Probe };
        assert_eq!(serde_json::to_string(&command).unwrap(), r#"{"id":1,"cmd":"probe"}"#);

        let server = ServerView {
            name: "🇩🇪 DE · VLESS · TCP".into(),
            kind: "vless".into(),
            delay: None,
            selected: false,
            probe: Some(ServerProbe {
                verdict: ProbeVerdict::Freeze,
                flaky: false,
                tcp_ok: Some(3),
                tcp_tries: Some(3),
                tcp_ms: Some(52),
                delay_ms: Some(140),
                dl_bytes: Some(10_985),
                dl_stalled: Some(true),
                dns: Some("same".into()),
                host: "secret.example.com".into(),
                port: 443,
            }),
            speed: None,
        };
        let json = serde_json::to_string(&server).unwrap();
        assert!(json.contains("freeze"));
        assert!(!json.contains("secret.example.com"));
        assert!(!json.contains("443"));

        let report = ProbeReport {
            network: ProbeNetwork { vpn: false, direct_checked: true, ..ProbeNetwork::default() },
            servers: 33,
            shared: Some("sent".into()),
        };
        assert_eq!(
            serde_json::to_string(&report).unwrap(),
            r#"{"network":{"vpn":false,"direct_checked":true},"servers":33,"shared":"sent"}"#
        );
    }
}
