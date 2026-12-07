// Тестовая служба для превью в браузере: ведёт себя как настоящая, но ничего не трогает.

import { isMac } from './platform';
import { inKillSwitch, programRule, siteRule } from './live';
import type { Transport } from './transport';
import type {
  AboutView,
  Connection,
  ConnectionView,
  ConnView,
  FailureView,
  IpColumn,
  IpReport,
  KEvent,
  KsProgramView,
  LogLine,
  PendingLink,
  ProbeReport,
  ProgramView,
  ServerProbe,
  Routing,
  Rule,
  ServerView,
  Service,
  Settings,
  StateView,
  UpdateView,
} from './types';

export type Scenario = 'off' | 'empty' | 'connected' | 'reconnecting' | 'down' | 'error' | 'expired' | 'traffic' | 'neighbors' | 'browser' | 'noproxy';

const GB = 1024 ** 3;
const nowS = () => Math.floor(Date.now() / 1000);
/** Превью: `?slow=1500` — служба отвечает на каждую команду за 1,5 с; `?fail=connect` — VPN не включается;
 *  `?fail=probe` — проверка серверов прерывается сменой сети; `?partial=1` — за отведённое время проверены не все;
 *  `?many=1` — у подписки 41 сервер (весь набор Mistgate). */
const PARAMS = new URLSearchParams(location.search);

/** Весь набор Mistgate: 6 стран, у трёх — ещё HY2 · WARP. Только имена и протоколы, без адресов. */
function mistgate(): ServerView[] {
  const flag = (cc: string) => String.fromCodePoint(...[...cc].map((c) => 0x1f1e6 + c.charCodeAt(0) - 65));
  return ['BY', 'DE', 'EE', 'NL', 'RU', 'TR'].flatMap((cc, ci) =>
    (
      [
        ['HY2', 'hysteria2'],
        ...(['DE', 'EE', 'NL'].includes(cc) ? [['HY2 · WARP', 'hysteria2']] : []),
        ['VLESS · TCP', 'vless'],
        ['VLESS · XHTTP', 'vless'],
        ['AWG2', 'wireguard'],
        ['AWG3.1', 'wireguard'],
      ] as [string, string][]
    ).map(([v, kind], i) => ({ name: `${flag(cc)} ${cc} · ${v}`, kind, delay: (ci * 7 + i * 13) % 11 === 3 ? null : 38 + ((ci * 31 + i * 17) % 90), selected: false })),
  );
}
const wait = (ms: number) => new Promise((r) => setTimeout(r, ms));

/** Итог проверки сервера в превью: часть VLESS «заморожена», TR · VLESS · TCP заблокирован, Trojan не проходит,
 *  AWG и HY2 работают, EE · HY2 и Helsinki-2 — нестабильно. Задержку проверка не меняет: её и не выдумываем. */
function mockProbe(s: ServerView, direct: boolean): ServerProbe {
  const n = s.name;
  const verdict: ServerProbe['verdict'] = /TR · VLESS · TCP/.test(n)
    ? 'tcp_blocked'
    : s.kind === 'trojan'
      ? 'handshake_failed'
      : s.kind === 'vless' && /Amsterdam|Frankfurt|· TCP|(DE|RU|NL) · VLESS · XHTTP/.test(n)
        ? 'freeze'
        : s.delay == null
          ? 'no_answer'
          : 'ok';
  const flaky = /EE · HY2$|Helsinki-2/.test(n);
  const answered = verdict === 'ok' || verdict === 'freeze';
  return {
    verdict,
    flaky,
    ...(answered && s.delay != null ? { delay_ms: s.delay } : {}),
    ...(answered ? { dl_bytes: verdict === 'freeze' ? 10985 : 131072, dl_stalled: verdict === 'freeze' } : {}),
    ...(direct
      ? { tcp_ok: verdict === 'tcp_blocked' ? 0 : flaky ? 2 : 3, tcp_tries: 3, ...(verdict === 'tcp_blocked' ? {} : { tcp_ms: 28 + (n.length % 40) }), dns: /RU ·/.test(n) ? ('different' as const) : ('same' as const) }
      : {}),
  };
}

function seed(): { connections: Connection[]; servers: Record<string, ServerView[]> } {
  // Данные из макета «kl!ck — интерактивный прототип»: так превью удобно сверять с ним.
  // ?flag=1 — название с флагом-эмодзи, как его присылает 3x-ui; ?unlimited=1 — подписка без лимита и срока;
  // ?announce=1 — объявление панели; ?many=1 — много серверов разных панелей.
  const sub: Connection = {
    id: 'p1',
    name: PARAMS.get('flag') ? '🇩🇪 Германия' : 'Моя подписка',
    kind: 'subscription',
    info: {
      upload: 2.1 * GB,
      download: 33.1 * GB,
      total: 100 * GB,
      expire: nowS() + 24 * 86400 + 3600,
      support_url: 'https://t.me/example_support',
      page_url: 'https://panel.example.com/',
      probe_report: 1,
      ...(PARAMS.get('announce') ? { announce: 'Продлить подписку можно на странице подписки' } : {}),
      ...(PARAMS.get('unlimited') ? { total: 0, expire: null } : {}),
    },
    updated_at: nowS() - 3600,
    update_interval_hours: 12,
    selected_server: 'Финляндия · Helsinki',
    probe_share: false,
  };
  const work: Connection = {
    id: 'p2',
    name: 'Рабочая',
    kind: 'subscription',
    info: { upload: 1.6 * GB, download: 42 * GB, total: 50 * GB, expire: nowS() + 2 * 86400 + 3600 },
    updated_at: nowS() - 7200,
    update_interval_hours: 12,
    selected_server: 'Нидерланды · Rotterdam',
  };
  const link: Connection = { id: 'p3', name: 'grpc', kind: 'link', info: null, updated_at: nowS(), update_interval_hours: null, selected_server: '🇳🇱 Нидерланды · 203.0.113.81' };
  return {
    connections: [sub, work, link],
    servers: {
      p1: [
        { name: 'Финляндия · Helsinki', kind: 'hysteria2', delay: 39, selected: true },
        { name: 'Нидерланды · Amsterdam', kind: 'vless', delay: 48, selected: false },
        { name: 'Германия · Frankfurt', kind: 'vless', delay: 61, selected: false },
        { name: 'США · New York', kind: 'trojan', delay: 142, selected: false },
        { name: 'Германия · Berlin', kind: 'hysteria2', delay: null, selected: false },
        ...(PARAMS.get('many') === '1'
          ? [
              ...mistgate(),
              { name: '🇧🇾 BY · HY2', kind: 'hysteria2', delay: 56, selected: false },
              { name: '🇧🇾 BY · AWG2', kind: 'wireguard', delay: 44, selected: false },
              { name: '[FI] Helsinki-2', kind: 'vless', delay: 41, selected: false },
              { name: 'AWG3.1', kind: 'wireguard', delay: null, selected: false },
            ]
          : []),
      ].filter((s, i, all) => all.findIndex((x) => x.name === s.name) === i),
      p2: [
        { name: 'Нидерланды · Rotterdam', kind: 'vless', delay: 52, selected: true },
        { name: 'Финляндия · Espoo', kind: 'hysteria2', delay: 44, selected: false },
      ],
      p3: [{ name: '🇳🇱 Нидерланды · 203.0.113.81', kind: 'vless', delay: 73, selected: true }],
    },
  };
}

const USER = 'C:\\Users\\user\\AppData';

function seedLists(): Record<Routing, Rule[]> {
  // Как в макете.
  return {
    selected: [
      { target: { kind: 'service', value: 'youtube' }, route: 'vpn' },
      { target: { kind: 'service', value: 'telegram' }, route: 'vpn' },
      { target: { kind: 'service', value: 'discord' }, route: 'vpn' },
      { target: { kind: 'service', value: 'instagram' }, route: 'vpn', enabled: false },
      { target: { kind: 'service', value: 'chatgpt' }, route: 'vpn' },
      { target: { kind: 'domain', value: 'notion.so' }, route: 'vpn' },
      { target: { kind: 'domain', value: 'medium.com' }, route: 'vpn' },
    ],
    all_vpn: [
      { target: { kind: 'domain', value: 'gosuslugi.ru' }, route: 'direct' },
      { target: { kind: 'domain', value: 'sberbank.ru' }, route: 'direct' },
      { target: { kind: 'domain', value: 'ozon.ru' }, route: 'direct' },
      { target: { kind: 'program', value: 'C:\\Program Files (x86)\\Steam' }, route: 'direct' },
    ],
  };
}

const CATALOG: Service[] = (
  [
    ['youtube', 'YouTube', 'youtube.com youtu.be googlevideo.com ytimg.com'],
    ['discord', 'Discord', 'discord.com discord.gg discordapp.com discord.media'],
    ['telegram', 'Telegram', 'telegram.org t.me telegra.ph'],
    ['instagram', 'Instagram', 'instagram.com cdninstagram.com'],
    ['facebook', 'Facebook', 'facebook.com fbcdn.net messenger.com'],
    ['whatsapp', 'WhatsApp', 'whatsapp.com whatsapp.net'],
    ['x', 'X (Twitter)', 'twitter.com x.com twimg.com'],
    ['chatgpt', 'ChatGPT', 'openai.com chatgpt.com oaistatic.com'],
    ['claude', 'Claude', 'claude.ai claude.com anthropic.com'],
    ['gemini', 'Gemini', 'gemini.google.com aistudio.google.com'],
    ['spotify', 'Spotify', 'spotify.com scdn.co'],
    ['roblox', 'Roblox', 'roblox.com rbxcdn.com'],
    ['notion', 'Notion', 'notion.so notion.site'],
    ['linkedin', 'LinkedIn', 'linkedin.com licdn.com'],
    ['netflix', 'Netflix', 'netflix.com nflxvideo.net'],
    ['soundcloud', 'SoundCloud', 'soundcloud.com sndcdn.com'],
    ['proton', 'Proton', 'proton.me protonmail.com'],
    ['speedtest', 'Speedtest', 'speedtest.net ookla.com'],
  ] as const
).map(([id, name, d]) => ({ id, name, domains: d.split(' '), cidrs: id === 'telegram' ? ['149.154.160.0/20'] : [] }));

const PROGRAMS: ProgramView[] = [
  { name: 'Google Chrome', path: 'C:\\Program Files\\Google\\Chrome\\Application\\chrome.exe', folder: 'C:\\Program Files\\Google\\Chrome\\Application', connections: 42 },
  { name: 'Discord', path: `${USER}\\Local\\Discord\\app-1.0.9259\\Discord.exe`, folder: `${USER}\\Local\\Discord`, connections: 14 },
  { name: 'Telegram Desktop', path: `${USER}\\Roaming\\Telegram Desktop\\Telegram.exe`, folder: `${USER}\\Roaming\\Telegram Desktop`, connections: 9 },
  { name: 'Steam', path: 'C:\\Program Files (x86)\\Steam\\steam.exe', folder: 'C:\\Program Files (x86)\\Steam', connections: 7 },
  { name: 'Roblox', path: `${USER}\\Local\\Roblox\\Versions\\version-6f8e1a2b3c4d5e6f\\RobloxPlayerBeta.exe`, folder: `${USER}\\Local\\Roblox`, connections: 5 },
  { name: 'Spotify', path: `${USER}\\Roaming\\Spotify\\Spotify.exe`, folder: `${USER}\\Roaming\\Spotify`, connections: 4 },
  { name: 'Яндекс Музыка', path: `${USER}\\Local\\Programs\\YandexMusic\\Яндекс Музыка.exe`, folder: `${USER}\\Local\\Programs\\YandexMusic`, connections: 3 },
  { name: 'Figma', path: `${USER}\\Local\\Figma\\app-125.4.9\\Figma.exe`, folder: `${USER}\\Local\\Figma`, connections: 2 },
  { name: 'tool', path: 'C:\\Users\\user\\Downloads\\tool.exe', folder: null, connections: 1 },
];

/** Соединения превью: хост, программа, куда пошло, байты в секунду. */
const FLOWS: [string, string, ConnView['route'], number][] = [
  ['rr3---sn-4g5e6nzz.googlevideo.com', 'chrome.exe', 'vpn', 900_000],
  ['www.youtube.com', 'chrome.exe', 'vpn', 40_000],
  ['gateway.discord.gg', 'Discord.exe', 'vpn', 12_000],
  ['media.discordapp.net', 'Discord.exe', 'vpn', 60_000],
  ['claude.ai', 'claude.exe', 'vpn', 8_000],
  ['149.154.167.51', 'Telegram.exe', 'vpn', 5_000],
  ['chatgpt.com', 'chrome.exe', 'vpn', 14_000],
  ['temu.com', 'chrome.exe', 'direct', 9_000],
  ['ya.ru', 'chrome.exe', 'direct', 3_000],
  ['online.sberbank.ru', 'chrome.exe', 'direct', 6_000],
  ['steamcommunity.com', 'steam.exe', 'direct', 20_000],
  ['music.yandex.ru', 'Яндекс Музыка.exe', 'direct', 160_000],
  ['ads.example.com', 'chrome.exe', 'block', 0],
];

/** Что в превью считается заблокированным в России (готовый набор). */
const BLOCKED = ['googlevideo.com', 'youtube.com', 'discord.gg', 'discordapp.net', 'claude.ai', 'chatgpt.com', 'instagram.com', '149.154.167.51'];

const exePath: Record<string, string> = {
  'chrome.exe': PROGRAMS[0].path,
  'Discord.exe': PROGRAMS[1].path,
  'Telegram.exe': PROGRAMS[2].path,
  'steam.exe': PROGRAMS[3].path,
  'Яндекс Музыка.exe': PROGRAMS[6].path,
};

function mockFolder(path: string): string {
  const parts = path.split('\\');
  if (!/\.exe$/i.test(path)) return path;
  parts.pop();
  while (parts.length > 1 && /^(app-|v)?\d+(\.\d+)+|^version-[0-9a-f]+$/i.test(parts[parts.length - 1])) parts.pop();
  if (parts[parts.length - 1]?.toLowerCase() === 'versions') parts.pop();
  const last = parts[parts.length - 1]?.toLowerCase() ?? '';
  if (parts.length <= 1 || ['downloads', 'desktop', 'documents', 'program files', 'program files (x86)'].includes(last)) fail('input.folder_too_broad');
  return parts.join('\\');
}

function ipColumn(c: Partial<IpColumn>): IpColumn {
  return { ipv4: null, ipv6: null, country: null, country_code: null, city: null, provider: null, asn: null, reverse_dns: null, vpn_detected: null, datacenter: null, error: null, ...c };
}

type Err = { code: string; params?: Record<string, unknown> };
const fail = (code: string, params?: Record<string, unknown>): never => {
  throw { code, params } as Err;
};

class MockService {
  private events = new Set<(e: KEvent) => void>();
  private service = new Set<(up: boolean) => void>();
  private st!: StateView;
  private settings!: Settings;
  private servers!: Record<string, ServerView[]>;
  /** Ссылки подключений по id — как secrets.bin у службы. */
  private sources: Record<string, string> = {};
  private timer?: ReturnType<typeof setInterval>;
  private level = 4;
  private flowsSince = Date.now();
  private log: LogLine[] = [];
  /** Проверка серверов: последняя по подключениям, идущая сейчас и когда итоги последний раз ушли панели. */
  private probeLast: Record<string, { checked_at: number; report: ProbeReport }> = {};
  private probing: Promise<ProbeReport> | null = null;
  private sharedAt = 0;
  /** Меняется, когда включают и выключают VPN или меняют режим: идущая проверка тогда прерывается. */
  private netEpoch = 0;

  constructor(scenario: Scenario) {
    this.reset(scenario);
  }

  reset(sc: Scenario) {
    clearInterval(this.timer);
    this.probeLast = {};
    this.netEpoch++;
    const { connections, servers } = seed();
    this.servers = servers;
    const empty = sc === 'empty';
    this.sources = empty ? {} : { p1: 'https://panel.example.com/sub/a1b2c3d4e5f6', p2: 'https://vpn.company.example/sub/77', p3: 'vless://00000000-0000-0000-0000-000000000000@203.0.113.81:443?type=grpc#grpc' };
    this.settings = {
      mode: sc === 'browser' || sc === 'noproxy' ? 'sys_proxy' : 'tun',
      routing: 'all_vpn',
      lists: seedLists(),
      connections: empty ? [] : connections,
      active_connection: empty ? null : 'p1',
      kill_switch: {
        enabled: true,
        programs: [
          { folder: 'C:\\Program Files\\qBittorrent', enabled: true },
          { folder: `${USER}\\Roaming\\Telegram Desktop`, enabled: true },
          { folder: `${USER}\\Local\\Discord`, enabled: true },
          { folder: 'C:\\Program Files\\Mozilla Firefox', enabled: false },
          { folder: 'D:\\Games\\OldGame', enabled: true },
        ],
      },
      blocked_preset: true,
      russia_direct: { domains: true, ips: true },
      on_server_down: 'reconnect',
      restore_on_logon: false,
      auto_update: true,
      notify: true,
      // `?countries=1` — список серверов сразу по странам.
      servers_by_country: new URLSearchParams(location.search).get('countries') !== '0',
      // `?theme=light` — посмотреть превью в светлой теме.
      // Как в макете — своя светлая тема; `?theme=dark` — тёмная.
      appearance: { theme: new URLSearchParams(location.search).get('theme') === 'dark' ? 'dark' : 'custom', base: 'light', accent: '#30d158', glass: PARAMS.get('glass') === '1' },
      on_exit: 'ask',
      language: 'ru',
    };
    this.log = [
      [-3600, 'info', 'служба запущена, данные: C:\\ProgramData\\klick · подключений: 2 · сервисов в каталоге: 18'],
      [-3590, 'info', 'Kill Switch: защищено exe 14, снято старых фильтров 0, адаптер нет'],
      [-2540, 'info', 'ядро запущено, режим VPN (TUN)'],
      [-2538, 'info', 'подключено: сервер отвечает, задержка 48 мс'],
      [-1800, 'warn', 'сервер не ответил на проверку, попытка 1 из 3'],
      [-1797, 'info', 'связь восстановлена'],
      [-600, 'info', 'подписка обновлена по расписанию'],
      [-120, 'error', 'ядро: соединение через VPN не удалось (адрес скрыт)'],
    ].map(([d, level, text]) => ({ at: Date.now() + (d as number) * 1000, level: level as LogLine['level'], text: text as string }));
    const vpn: StateView['vpn'] = (
      { off: 'off', empty: 'off', connected: 'connected', reconnecting: 'reconnecting', down: 'server_down', error: 'error', expired: 'off', traffic: 'off', neighbors: 'connected', browser: 'connected', noproxy: 'connected' } as const
    )[sc];
    const running = vpn === 'connected' || vpn === 'reconnecting' || vpn === 'server_down';
    const first = this.settings.connections[0];
    if (sc === 'expired' && first?.info) first.info.expire = nowS() - 9 * 86400;
    if (sc === 'traffic' && first?.info) first.info.download = first.info.total - first.info.upload;
    if (sc === 'down' && first) {
      this.servers.p1.forEach((x) => (x.selected = x.name === 'Германия · Berlin'));
      first.selected_server = 'Германия · Berlin';
    }
    this.st = {
      vpn,
      mode: sc === 'browser' || sc === 'noproxy' ? 'sys_proxy' : 'tun',
      routing: 'all_vpn',
      kill_switch: true,
      connection: this.view(),
      server: this.active()?.selected_server ?? null,
      since: running ? nowS() - 2537 : null,
      attempt: vpn === 'reconnecting' ? [2, 3] : null,
      error: vpn === 'error' ? 'core.start_failed' : null,
      // ?update=1 — вышла новая версия (строка «Обновить» в настройках).
      update: PARAMS.get('update') ? '0.5.3' : null,
    };
    if (running) this.startTraffic();
    if (sc === 'neighbors') setTimeout(() => this.emit({ ev: 'notice', code: 'neighbors.conflict', params: { names: ['zapret'] } }), 700);
    if (sc === 'browser') setTimeout(() => this.emit({ ev: 'notice', code: 'neighbors.browser_proxy', params: { names: ['Touch VPN в Chrome'] } }), 700);
    if (sc === 'noproxy') setTimeout(() => this.emit({ ev: 'notice', code: 'killswitch.no_proxy', params: { folders: ['C:\\Program Files\\qBittorrent'], names: ['qBittorrent'] } }), 700);
    this.service.forEach((cb) => cb(true));
  }

  private active(): Connection | undefined {
    return this.settings.connections.find((c) => c.id === this.settings.active_connection);
  }

  private view(): ConnectionView | null {
    const c = this.active();
    return c ? { id: c.id, name: c.name, info: c.info, probe_share: !!c.probe_share, probe_last: this.probeLast[c.id] ?? null } : null;
  }

  /** Проверка серверов активного подключения отдельным ядром: 2–4 секунды в превью, с `?slow` дольше. */
  private async runProbe(id: string, list: ServerView[]): Promise<ProbeReport> {
    const epoch = this.netEpoch;
    const tun = this.st.mode === 'tun' && this.running();
    await wait(Math.max(2000 + Math.random() * 2000, (Number(PARAMS.get('slow')) || 0) * 8));
    if (PARAMS.get('fail') === 'probe' || epoch !== this.netEpoch) fail('probe.network_changed');
    const n = PARAMS.get('partial') ? Math.min(list.length, Math.ceil(list.length * 0.8)) : list.length;
    list.forEach((s, i) => (s.probe = i < n ? mockProbe(s, !tun) : undefined));
    const share = !!this.active()?.probe_share;
    const recent = Date.now() - this.sharedAt < 600_000;
    if (share && !recent) this.sharedAt = Date.now();
    const report: ProbeReport = {
      // Оператор и регион служба узнаёт, только когда включена отправка панели.
      network: { vpn: tun, direct_checked: !tun, asn: 8359, country: 'RU', net_type: 'mobile', ...(share ? { operator: 'MTS PJSC', region: 'Moscow' } : {}) },
      servers: n,
      ...(share ? { shared: recent ? ('later' as const) : ('sent' as const) } : {}),
    };
    this.probeLast[id] = { checked_at: nowS(), report };
    this.emit({ ev: 'servers', connection: id });
    this.emitState();
    return report;
  }

  /** Куда ядро превью отправит соединение: Kill Switch, правила списка, готовые наборы. */
  private routeOf(host: string, path: string | null): ConnView['route'] {
    const list = this.settings.lists[this.settings.routing];
    if (inKillSwitch(this.settings.kill_switch, path)) return 'vpn';
    const rule = programRule(list, path) ?? siteRule(list, host, CATALOG);
    if (rule) return rule.route;
    if (this.settings.routing === 'selected') return this.settings.blocked_preset !== false && BLOCKED.some((d) => host === d || host.endsWith(`.${d}`)) ? 'vpn' : 'direct';
    return this.settings.russia_direct.domains && /.(ru|рф)$/.test(host) ? 'direct' : 'vpn';
  }

  private running() {
    return this.st.vpn === 'connected' || this.st.vpn === 'reconnecting' || this.st.vpn === 'server_down';
  }

  private bySource(source: string): Connection | undefined {
    const src = source.trim();
    return this.settings.connections.find((c) => this.sources[c.id]?.trim() === src);
  }

  private emit(e: KEvent) {
    this.events.forEach((cb) => cb(e));
  }

  private emitState() {
    this.st = { ...this.st, connection: this.view(), server: this.active()?.selected_server ?? null };
    this.emit({ ev: 'state', state: this.st });
  }

  private startTraffic() {
    clearInterval(this.timer);
    this.timer = setInterval(() => {
      this.level = Math.min(14, Math.max(0.3, this.level + (Math.random() - 0.45) * 2.2));
      const down = (this.level * 1e6) / 8;
      const up = ((this.level * (0.12 + Math.random() * 0.2)) * 1e6) / 8;
      this.emit({ ev: 'traffic', up, down });
    }, 1000);
  }

  onEvent(cb: (e: KEvent) => void) {
    this.events.add(cb);
    return () => this.events.delete(cb);
  }

  onService(cb: (up: boolean) => void) {
    this.service.add(cb);
    cb(this.up);
    return () => this.service.delete(cb);
  }

  /** Служба на связи; `__klickMock.serviceDown(5000)` — пропала на 5 секунд и вернулась. */
  private up = true;
  serviceDown(ms: number) {
    this.up = false;
    this.service.forEach((cb) => cb(false));
    setTimeout(() => {
      this.up = true;
      this.service.forEach((cb) => cb(true));
    }, ms);
  }

  /** Для стресс-проверок превью: событие от «службы» и сколько у неё слушателей. */
  fire(e: KEvent | 'state') {
    if (e === 'state') this.emitState();
    else this.emit(e);
  }
  stats() {
    return { events: this.events.size, service: this.service.size, vpn: this.st.vpn };
  }

  async call(cmd: string, args: any): Promise<unknown> {
    await wait(Number(PARAMS.get('slow')) || 120);
    if (!this.up) fail('service.unreachable');
    switch (cmd) {
      case 'status':
      case 'subscribe':
        return this.st;
      case 'settings':
        return this.settings;
      case 'connect': {
        if (!this.active()) fail('vpn.no_connection');
        if (this.running()) return this.st;
        this.st = { ...this.st, vpn: 'connecting', error: null };
        this.netEpoch++;
        this.emitState();
        await wait(900);
        if (PARAMS.get('fail') === 'connect') {
          this.st = { ...this.st, vpn: 'error', error: 'core.start_failed' };
          this.emitState();
          return fail('core.start_failed');
        }
        this.st = { ...this.st, vpn: 'connected', since: nowS(), attempt: null };
        this.startTraffic();
        this.emitState();
        return this.st;
      }
      case 'disconnect':
        clearInterval(this.timer);
        this.netEpoch++;
        this.st = { ...this.st, vpn: 'off', since: null, attempt: null, error: null };
        this.emitState();
        return this.st;
      case 'set_mode':
        if (this.settings.mode !== args.mode) this.netEpoch++;
        this.settings.mode = args.mode;
        this.st = { ...this.st, mode: args.mode };
        this.emitState();
        return this.st;
      case 'set_routing':
        this.settings.routing = args.routing;
        this.st = { ...this.st, routing: args.routing };
        this.emitState();
        return this.st;
      case 'servers':
        return this.servers[this.settings.active_connection ?? ''] ?? [];
      case 'speed_test': {
        await wait(3000);
        const list = this.servers[this.settings.active_connection ?? ''] ?? [];
        const cur = list.find((s) => s.selected) ?? list[0];
        const down = Math.round((40 + Math.random() * 60) * 10) / 10;
        if (cur) cur.speed = down;
        return { server: cur?.name ?? null, down, up: Math.round((10 + Math.random() * 20) * 10) / 10 };
      }
      case 'connection_servers':
        await wait(500);
        return this.servers[args.id as string] ?? [];
      case 'test_latency': {
        await wait(1400);
        const list = this.servers[this.settings.active_connection ?? ''] ?? [];
        list.forEach((s) => {
          const base = s.delay ?? 90 + Math.random() * 80;
          s.delay = Math.random() < 0.12 ? null : Math.max(18, Math.round(base * (0.85 + Math.random() * 0.3)));
        });
        return list;
      }
      case 'probe': {
        const id = this.settings.active_connection;
        if (!id) return fail('vpn.no_connection');
        const list = this.servers[id] ?? [];
        if (!list.length) fail('sub.no_servers');
        // Вторая проверка, пока идёт первая, присоединяется к ней.
        this.probing ??= this.runProbe(id, list).finally(() => (this.probing = null));
        return this.probing;
      }
      case 'probe_share': {
        const c = this.settings.connections.find((x) => x.id === args.id);
        if (!c) return fail('conn.not_found');
        if (!c.info?.probe_report) fail('probe.share_unavailable');
        c.probe_share = !!args.enabled;
        this.emitState();
        return { id: c.id, name: c.name, info: c.info, probe_share: c.probe_share, probe_last: this.probeLast[c.id] ?? null };
      }
      case 'select_server': {
        const list = this.servers[this.settings.active_connection ?? ''] ?? [];
        if (!list.some((s) => s.name === args.name)) fail('server.not_found');
        list.forEach((s) => (s.selected = s.name === args.name));
        const a = this.active();
        if (a) a.selected_server = args.name;
        if (this.running()) this.emit({ ev: 'notice', code: 'server.switched', params: { server: args.name, reason: 'user' } });
        this.emitState();
        return this.st;
      }
      case 'select_connection': {
        if (!this.settings.connections.some((c) => c.id === args.id)) fail('conn.not_found');
        this.settings.active_connection = args.id;
        if (this.running()) {
          this.st = { ...this.st, vpn: 'connecting' };
          this.emitState();
          await wait(700);
          this.st = { ...this.st, vpn: 'connected', since: nowS() };
        }
        this.emitState();
        return this.st;
      }
      case 'refresh_connection': {
        await wait(900);
        if (Math.random() < 0.15) fail('sub.http_status', { status: 502 });
        const c = this.settings.connections.find((x) => x.id === args.id);
        if (!c) return fail('conn.not_found');
        c.updated_at = nowS();
        this.emitState();
        return { id: c.id, name: c.name, info: c.info };
      }
      case 'rename_connection': {
        const c = this.settings.connections.find((x) => x.id === args.id);
        if (!c) return fail('conn.not_found');
        const name = String(args.name ?? '').trim().slice(0, 64);
        if (!name) return fail('input.empty_name');
        c.name = name;
        this.emitState();
        this.emit({ ev: 'settings' });
        return this.settings;
      }
      case 'connection_link': {
        const c = this.settings.connections.find((x) => x.id === args.id);
        if (!c) return fail('conn.not_found');
        if (c.kind === 'file') return fail('conn.no_link');
        return this.sources[args.id] ?? fail('conn.secret_missing');
      }
      case 'delay': {
        if (!this.running()) return { delay: null };
        const s = (this.servers[this.settings.active_connection ?? ''] ?? []).find((x) => x.selected);
        return { delay: s?.delay != null ? Math.max(18, Math.round(s.delay * (0.85 + Math.random() * 0.3) + (Math.random() < 0.1 ? 30 : 0))) : null };
      }
      case 'remove_connection': {
        const wasActive = this.settings.active_connection === args.id;
        if (wasActive && this.running()) {
          clearInterval(this.timer);
          this.st = { ...this.st, vpn: 'off', since: null };
        }
        this.settings.connections = this.settings.connections.filter((c) => c.id !== args.id);
        delete this.sources[args.id];
        if (wasActive) this.settings.active_connection = this.settings.connections[0]?.id ?? null;
        this.emitState();
        return this.st;
      }
      case 'find_connection': {
        const c = this.bySource(String(args.source ?? ''));
        return c ? { id: c.id, name: c.name, info: c.info } : null;
      }
      case 'add_connection': {
        const src = String(args.source ?? '').trim();
        const scheme = src.split('://')[0]?.toLowerCase();
        const dup = this.bySource(src);
        if (dup) return fail('conn.exists', { id: dup.id, name: dup.name });
        await wait(800);
        const id = Math.random().toString(16).slice(2, 10);
        let c: Connection;
        if (scheme === 'https' || scheme === 'http') {
          c = { id, name: args.name || new URL(src).hostname, kind: 'subscription', info: { upload: 0, download: 1.2 * GB, total: 100 * GB, expire: nowS() + 30 * 86400 }, updated_at: nowS(), update_interval_hours: 12, selected_server: 'Нидерланды · Amsterdam' };
          this.servers[id] = [
            { name: 'Нидерланды · Amsterdam', kind: 'vless', delay: null, selected: true },
            { name: 'Турция · Istanbul', kind: 'vless', delay: null, selected: false },
          ];
        } else if (['vless', 'vmess', 'trojan', 'ss', 'hysteria2', 'hy2', 'tuic'].includes(scheme ?? '')) {
          const name = args.name || decodeURIComponent(src.split('#')[1] ?? '') || 'Сервер';
          c = { id, name, kind: 'link', info: null, updated_at: nowS(), update_interval_hours: null, selected_server: name };
          this.servers[id] = [{ name, kind: scheme ?? '', delay: null, selected: true }];
        } else {
          return fail('input.unknown_format');
        }
        this.settings.connections.push(c);
        this.sources[id] = src;
        if (!this.settings.active_connection) this.settings.active_connection = id;
        this.emitState();
        return { id, name: c.name, info: c.info };
      }
      case 'import_file': {
        const id = Math.random().toString(16).slice(2, 10);
        const name = String(args.file_name ?? 'Файл').replace(/\.[^.]+$/, '');
        const c: Connection = { id, name, kind: 'file', info: null, updated_at: nowS(), update_interval_hours: null, selected_server: 'proxy-1' };
        this.servers[id] = [{ name: 'proxy-1', kind: 'vless', delay: null, selected: true }];
        this.settings.connections.push(c);
        if (!this.settings.active_connection) this.settings.active_connection = id;
        this.emitState();
        return { id, name, info: null };
      }
      case 'set_preferences': {
        const p = args.prefs ?? {};
        if (p.browser_vpn !== undefined) this.settings.browser_vpn = p.browser_vpn;
        if (p.tun_options !== undefined) this.settings.tun_options = p.tun_options;
        if (p.blocked_preset !== undefined) this.settings.blocked_preset = p.blocked_preset;
        if (p.ru_domains !== undefined) this.settings.russia_direct.domains = p.ru_domains;
        if (p.ru_ips !== undefined) this.settings.russia_direct.ips = p.ru_ips;
        if (p.on_server_down !== undefined) this.settings.on_server_down = p.on_server_down;
        if (p.restore_on_logon !== undefined) this.settings.restore_on_logon = p.restore_on_logon;
        if (p.auto_update !== undefined) this.settings.auto_update = p.auto_update;
        if (p.notify !== undefined) this.settings.notify = p.notify;
        if (p.servers_by_country !== undefined) this.settings.servers_by_country = p.servers_by_country;
        if (p.appearance !== undefined) this.settings.appearance = p.appearance;
        if (p.on_exit !== undefined) this.settings.on_exit = p.on_exit;
        return this.settings;
      }
      case 'full_kill_switch_set':
        this.settings.full_kill_switch = args.enabled;
        this.st = { ...this.st, full_kill_switch_active: args.enabled, kill_switch: args.enabled || this.settings.kill_switch.enabled };
        this.emitState();
        return this.st;
      case 'kill_switch_set':
        this.settings.kill_switch.enabled = args.enabled;
        this.st = { ...this.st, kill_switch: args.enabled || !!this.st.full_kill_switch_active };
        this.emitState();
        return this.settings.kill_switch;
      case 'kill_switch_add': {
        const folder = mockFolder(String(args.folder));
        if (this.settings.kill_switch.programs.some((p) => p.folder.toLowerCase() === folder.toLowerCase())) fail('list.duplicate');
        this.settings.kill_switch.programs.push({ folder, enabled: true });
        return this.settings.kill_switch;
      }
      case 'kill_switch_remove': {
        const before = this.settings.kill_switch.programs.length;
        this.settings.kill_switch.programs = this.settings.kill_switch.programs.filter((p) => p.folder.toLowerCase() !== String(args.folder).toLowerCase());
        if (this.settings.kill_switch.programs.length === before) fail('list.not_found');
        return this.settings.kill_switch;
      }
      case 'kill_switch_program': {
        const p = this.settings.kill_switch.programs.find((x) => x.folder.toLowerCase() === String(args.folder).toLowerCase());
        if (!p) return fail('list.not_found');
        p.enabled = args.enabled;
        return this.settings.kill_switch;
      }
      case 'program_names': {
        const known: Record<string, string> = {
          'C:\\Program Files\\qBittorrent': 'qBittorrent',
          'C:\\Program Files\\Mozilla Firefox': 'Firefox',
          'C:\\Program Files (x86)\\Steam': 'Steam',
          'C:\\Program Files\\Google\\Chrome\\Application': 'Google Chrome',
          [`${USER}\\Roaming\\Telegram Desktop`]: 'Telegram Desktop',
          [`${USER}\\Local\\Discord`]: 'Discord',
          [`${USER}\\Local\\Roblox`]: 'Roblox',
          [`${USER}\\Local\\Programs\\YandexMusic`]: 'Яндекс Музыка',
        };
        return Object.fromEntries((args.folders as string[]).filter((f) => known[f]).map((f) => [f, known[f]]));
      }
      case 'kill_switch_status':
        return this.settings.kill_switch.programs.map((p): KsProgramView => ({
          ...p,
          exes: p.folder.startsWith('D:\\Games\\OldGame') ? 0 : 3,
          no_proxy: this.st.mode === 'sys_proxy' && this.st.vpn === 'connected' && p.folder.endsWith('qBittorrent'),
        }));
      case 'resume':
        return this.st;
      case 'about': {
        const about: AboutView = isMac
          ? { version: '0.4.0', core_version: 'v1.19.31', mixed_port: 7890, data_dir: '/Library/Application Support/klick', os: 'macOS 15.1 Sequoia · Apple Silicon', dev: false }
          : { version: '0.4.0', core_version: 'v1.19.31', mixed_port: 7890, data_dir: 'C:\\ProgramData\\klick', os: 'Windows 11 · 25H2 · x64', dev: false };
        return about;
      }
      case 'log':
        return this.log;
      case 'log_clear':
        this.log = [];
        return [];
      case 'report':
        return `kl!ck 0.4.0 · ядро v1.19.31 · Windows 11 · 25H2 · x64\nСостояние: ${this.st.vpn} · режим ${this.st.mode} · положение ${this.st.routing}\n(превью: тестовая служба)`;
      case 'check_update': {
        await wait(1100);
        const u: UpdateView = { current: '0.4.0', latest: '0.3.0', url: 'https://github.com/vbu00/klick/releases/tag/v0.3.0', newer: false, installable: false };
        return u;
      }
      case 'install_update': {
        const total = 41 * 1048576;
        for (let got = 0; got < total; got += 2.3 * 1048576) {
          this.emit({ ev: 'update_progress', stage: 'download', got, total });
          await wait(250);
        }
        this.emit({ ev: 'update_progress', stage: 'verify', got: total, total });
        await wait(600);
        this.emit({ ev: 'update_progress', stage: 'install', got: total, total });
        return { version: '0.5.4' };
      }
      case 'catalog':
        return { services: CATALOG };
      case 'programs':
        await wait(300);
        return PROGRAMS;
      case 'list_add': {
        const list = this.settings.lists[args.position as Routing];
        const rule: Rule = structuredClone(args.rule);
        const t = rule.target;
        if (t.kind === 'domain') {
          const v = t.value.trim().toLowerCase().replace(/^[a-z]+:\/\//, '').split(/[/?#]/)[0].replace(/^\*?\./, '');
          if (!/^[a-z0-9а-яё-]+(\.[a-z0-9а-яё-]+)*$/.test(v)) fail('input.bad_domain');
          t.value = v;
        } else if (t.kind === 'ip') {
          if (!/^[\d.]+(\/\d{1,2})?$|^[0-9a-f:]+(\/\d{1,3})?$/i.test(t.value.trim())) fail('input.bad_ip');
          t.value = t.value.includes('/') ? t.value.trim() : `${t.value.trim()}/32`;
        } else if (t.kind === 'program') {
          t.value = mockFolder(t.value);
        }
        if (list.some((r) => r.target.kind === t.kind && r.target.value.toLowerCase() === t.value.toLowerCase())) fail('list.duplicate');
        list.push({ ...rule, enabled: rule.enabled ?? true });
        return list;
      }
      case 'list_remove': {
        const list = this.settings.lists[args.position as Routing];
        if (args.index >= list.length) fail('list.bad_index');
        list.splice(args.index, 1);
        return list;
      }
      case 'list_set_route': {
        const list = this.settings.lists[args.position as Routing];
        if (!list[args.index]) fail('list.bad_index');
        list[args.index].route = args.route;
        return list;
      }
      case 'list_set_enabled': {
        const list = this.settings.lists[args.position as Routing];
        if (!list[args.index]) fail('list.bad_index');
        list[args.index].enabled = args.enabled;
        return list;
      }
      case 'connections': {
        if (!this.running()) return [];
        const secs = (Date.now() - this.flowsSince) / 1000 + 40;
        return FLOWS.map(([host, process, route, rate], i): ConnView => ({
          host,
          process,
          process_path: exePath[process] ?? null,
          route: route === 'block' ? route : this.routeOf(host, exePath[process] ?? null),
          rule: route === 'direct' ? 'Match' : 'RuleSet',
          network: i === 5 ? 'udp' : 'tcp',
          download: Math.round(rate * secs * (0.9 + (i % 3) * 0.05)),
          upload: Math.round(rate * secs * 0.08),
        }));
      }
      case 'failures': {
        const now = nowS();
        const list: FailureView[] = [
          { host: 'chatgpt.com', route: 'vpn', error: 'dial tcp 104.18.32.47:443: i/o timeout', at: now - 95 },
          { host: 'example.org', route: 'direct', error: 'connection reset by peer', at: now - 640 },
          { host: 'cdn.game-files.net', route: 'direct', error: 'EOF', at: now - 1900 },
        ];
        return this.running() ? list : [];
      }
      case 'connection_journal':
        return [];
      case 'ip_check': {
        await wait(1600);
        const tun = this.settings.mode === 'tun';
        const report: IpReport = {
          via_vpn: this.running()
            ? ipColumn({ ipv4: '185.199.110.42', country: 'Netherlands', country_code: 'NL', city: 'Amsterdam', provider: 'Datacamp Limited', asn: 60068, reverse_dns: 'unn-185-199-110-42.datapacket.com', vpn_detected: true, datacenter: true })
            : null,
          direct: ipColumn({ ipv4: '95.24.113.7', ipv6: '2a02:2698:7c21::1f', country: 'Russia', country_code: 'RU', city: 'Moscow', provider: 'Home ISP', asn: 8402, reverse_dns: 'host-95-24-113-7.example.net', vpn_detected: false, datacenter: false }),
          ipv6_leak: this.running() && tun && this.settings.routing === 'all_vpn' ? false : null,
          dns_protected: this.running() && tun ? true : null,
          checked_at: nowS(),
        };
        return report;
      }
      default:
        return fail('unknown');
    }
  }
}

let autostart = true;

/** Превью: `?add=<https-ссылка>&name=…` — окно открыли ссылкой klick://add; `?add=bad` — ссылка не подошла.
 *  Настоящий разбор — в klick-core (deeplink.rs), здесь только чтобы посмотреть экраны. */
function previewLink(url: string | null, name: string | null): PendingLink | null {
  if (url === null) return null;
  if (!/^https:\/\/[^\s/?#]+\S*$/.test(url)) return { url: null, name: null, host: null };
  return { url, name: name?.slice(0, 64) || null, host: new URL(url).hostname };
}

export function createMockTransport(): Transport {
  const params = new URLSearchParams(location.search);
  const svc = new MockService((params.get('s') as Scenario) || 'off');
  let pending = previewLink(params.get('add'), params.get('name'));
  const linkListeners = new Set<() => void>();
  (window as any).__klickMock = {
    setScenario: (s: Scenario) => svc.reset(s),
    /** Служба пропала на `ms` и вернулась. */
    serviceDown: (ms = 5000) => svc.serviceDown(ms),
    /** Событие службы, например `{ ev: 'traffic', up: 1e5, down: 1e6 }`, и число слушателей — для стресс-проверок. */
    emit: (e: KEvent | 'state') => svc.fire(e),
    stats: () => svc.stats(),
    /** Проверка серверов из консоли — например, в окне трея, где своей кнопки нет. */
    probe: () => svc.call('probe', undefined),
    /** Ссылка klick://add пришла, пока окно открыто: `__klickMock.openLink('https://…', 'Имя')`. */
    openLink: (url: string, name?: string) => {
      pending = previewLink(url, name ?? null);
      linkListeners.forEach((cb) => cb());
    },
  };
  const view = params.get('view') === 'tray' ? 'tray' : 'main';
  return {
    kind: 'mock',
    window: view,
    call: <T>(cmd: string, args?: unknown) => svc.call(cmd, args) as Promise<T>,
    onEvent: (cb) => {
      const off = svc.onEvent(cb);
      return () => void off();
    },
    onService: (cb) => {
      const off = svc.onService(cb);
      return () => void off();
    },
    win: { minimize() {}, hide() {} },
    pickExe: async () => (isMac ? '/Applications/Discord.app' : 'C:\\Games\\Genshin Impact\\Genshin Impact Game\\GenshinImpact.exe'),
    openUrl: async (url) => void window.open(url, '_blank', 'noopener'),
    openMain: (target) => console.info('[превью] открыть главное окно', target ?? ''),
    hideTray: () => console.info('[превью] спрятать окно трея'),
    fitTray: () => undefined,
    clipboardText: async () => 'vless://00000000-0000-0000-0000-000000000000@example.com:443?type=grpc#Превью',
    scanQr: async () => 'https://panel.example.com/sub/qr-preview',
    repairService: async () => console.info('[превью] перезапуск службы'),
    exit: async (clearProxy) => console.info('[превью] выход', { clearProxy }),
    isActive: async () => document.visibilityState === 'visible' && document.hasFocus(),
    notify: async (title, text, target) => console.info('[превью] уведомление Windows:', title, text, target),
    onNavigate: () => () => undefined,
    onExitRequest: () => () => undefined,
    takePendingLink: async () => {
      const p = pending;
      pending = null;
      return p;
    },
    onAddLink: (cb) => {
      linkListeners.add(cb);
      return () => void linkListeners.delete(cb);
    },
    autostart: {
      get: async () => autostart,
      set: async (on) => {
        autostart = on;
      },
    },
  };
}
