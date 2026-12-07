import { useEffect, useState } from 'react';
import { errorText } from '../lib/i18n';
import { inKillSwitch, programRule, siteRule } from '../lib/live';
import { isIos, PLATFORM } from '../lib/platform';
import { useStore } from '../lib/store';
import type { ConnView, ErrorInfo, IpReport, Route, Rule, Service, Settings, StateView } from '../lib/types';
import { css } from './css';
import { ActionButton, Cap, Group, NavRow, Seg } from './ui';

const direction: Record<Route, string> = { vpn: 'Через VPN', direct: 'Напрямую', block: 'Заблокировано' };
const formBody = css('display: grid; gap: 10px; padding: 14px 0; min-width: 0');

function normalizeHost(value: string) {
  const raw = value.trim().toLowerCase();
  if (!raw) return '';
  try {
    const bareIpv6 = /^[0-9a-f:]+$/.test(raw) && (raw.match(/:/g)?.length ?? 0) > 1;
    const url = new URL(raw.includes('://') ? raw : 'https://' + (bareIpv6 ? '[' + raw + ']' : raw));
    if (!['http:', 'https:'].includes(url.protocol)) return '';
    return url.hostname.replace(/^\[|\]$|\.$/g, '');
  } catch {
    return '';
  }
}

function isLocal(host: string) {
  if (host === 'localhost' || /\.(local|lan|localhost)$/.test(host)) return true;
  if (host.includes(':')) return /^(::1$|f[cd]|fe[89ab]|ff)/.test(host);
  if (!/^\d+\.\d+\.\d+\.\d+$/.test(host)) return false;
  const [a, b] = host.split('.').map(Number);
  return a === 10 || a === 127 || (a === 172 && b >= 16 && b <= 31) ||
    (a === 192 && b === 168) || (a === 169 && b === 254) ||
    (a === 100 && b >= 64 && b <= 127) || (a >= 224 && a <= 239) || host === '255.255.255.255';
}

function describeRule(rule: Rule) {
  return `${direction[rule.route]} · правило ${rule.target.value}`;
}

function prediction(settings: Settings, state: StateView, host: string, program: string, catalog: Service[]) {
  const rules = settings.lists[settings.routing];
  const programMatch = programRule(rules, program);
  const hostMatch = host ? siteRule(rules, host, catalog) : undefined;
  const matchedBlock = () => {
    const blocked = rules.filter((rule) => rule.route === 'block');
    return programRule(blocked, program) ?? (host ? siteRule(blocked, host, catalog) : undefined);
  };
  if (settings.full_kill_switch) {
    if (!state.full_kill_switch_active) return 'Полная защита недоступна';
    const blocked = matchedBlock();
    return blocked ? describeRule(blocked) : 'Через VPN · полный Kill Switch, прямые исключения приостановлены';
  }
  if (state.mode !== 'tun' && program) return 'В режиме системного прокси путь зависит от настроек приложения';
  const browser = program.split(/[\\/]/).pop()?.toLowerCase();
  if (state.mode === 'tun' && PLATFORM === 'win' && settings.browser_vpn && browser &&
    /^(chrome|msedge|firefox|brave|opera|vivaldi|browser|chromium)\.exe$/.test(browser)) {
    const blocked = matchedBlock();
    return blocked ? describeRule(blocked) : 'Через VPN · включено «Браузеры через VPN»';
  }
  if (isLocal(host)) return 'Напрямую · локальная сеть';
  if (program && inKillSwitch(settings.kill_switch, program)) return 'Через VPN · правило Kill Switch для программы';
  if (hostMatch || programMatch) {
    if (hostMatch && programMatch && hostMatch.route !== programMatch.route) {
      return `Найдены разные правила: ${describeRule(programMatch)} и ${describeRule(hostMatch)}. Итог виден в текущих соединениях.`;
    }
    const rule = hostMatch ?? programMatch;
    if (rule) return describeRule(rule);
  }
  if (settings.routing === 'selected' && settings.blocked_preset !== false) return 'По умолчанию напрямую. Набор «Заблокированное в РФ» может отправить адрес через VPN.';
  if (settings.routing === 'all_vpn' && (settings.russia_direct.domains || settings.russia_direct.ips)) {
    return 'По умолчанию через VPN. Готовые исключения проверяются ядром после определения адреса.';
  }
  return settings.routing === 'selected' ? 'Напрямую · маршрут по умолчанию' : 'Через VPN · маршрут по умолчанию';
}

export function RouteCheck({ settings, state, catalog, connections }: { settings: Settings; state: StateView; catalog: Service[]; connections: ConnView[] }) {
  const { transport, toast } = useStore();
  const [kind, setKind] = useState<'site' | 'program'>('site');
  const [value, setValue] = useState('');
  const host = kind === 'site' ? normalizeHost(value) : '';
  const path = kind === 'program' ? value.trim() : '';
  const live = connections.find((c) => (host && c.host.toLowerCase() === host) || (path && c.process_path?.toLowerCase() === path.toLowerCase()));
  return <>
    <Cap>Проверка маршрута</Cap>
    <Group>{[
      <div key="route" style={formBody}>
        {!isIos && <Seg value={kind} options={[[ 'site', 'Сайт или IP' ], [ 'program', 'Программа' ]]} onChange={(next) => { setKind(next); setValue(''); }} />}
        <input className="bm-field" aria-label={kind === 'site' ? 'Адрес для проверки' : 'Путь к программе для проверки'} placeholder={kind === 'site' ? 'example.com или IP' : 'Полный путь к программе'} value={value} onChange={(e) => setValue(e.target.value)} />
        {state.vpn === 'off' && <div className="note">VPN выключен. Ниже показан прогноз после подключения.</div>}
        {value.trim() && <div role="status" className="note">
          {host || path ? `По настройкам · ${prediction(settings, state, host, path, catalog)}` : 'Введите корректный адрес.'}
          {live && <div>Сейчас · {direction[live.route]}{live.rule ? ` · ${live.rule}` : ''}</div>}
        </div>}
      </div>,
      kind === 'program' ? <NavRow key="picker" title="Выбрать программу" sub="" onClick={() => void transport.pickExe().then((picked) => { if (picked) setValue(picked); }).catch(() => toast('Не удалось открыть список файлов', undefined, 'warn'))} /> : null,
    ]}</Group>
  </>;
}

interface JournalEntry {
  at: number;
  kind: string;
  full_kill_switch_active: boolean;
  elapsed_ms: number | null;
}

const events: Record<string, string> = {
  service_started: 'Служба запущена', connected: 'VPN подключён', disconnected: 'VPN отключён',
  network_changed: 'Сеть сменилась', reconnecting: 'Переподключение', server_down: 'Сервер не отвечает',
  connection_error: 'Ошибка подключения', core_exited: 'Ядро остановилось', recovered: 'Связь восстановлена',
};

export function ConnectionJournal() {
  const { transport } = useStore();
  const [entries, setEntries] = useState<JournalEntry[]>();
  const [unavailable, setUnavailable] = useState(false);
  useEffect(() => {
    let active = true;
    const load = () => void transport.call<JournalEntry[]>('connection_journal').then((rows) => {
      if (active) { setEntries(rows); setUnavailable(false); }
    }).catch(() => { if (active) setUnavailable(true); });
    load();
    const timer = setInterval(load, 5000);
    return () => { active = false; clearInterval(timer); };
  }, [transport]);
  const latest = entries?.slice(-10).reverse() ?? [];
  return <>
    <Cap>Журнал обрывов</Cap>
    <Group>{latest.length ? latest.map((entry, index) => (
        <div key={entry.at + ':' + index} className="rrow">
          <div style={css('flex: 1; min-width: 0')}>
            <div>{events[entry.kind] ?? entry.kind}</div>
            <div className="note">{entry.full_kill_switch_active ? 'Полный Kill Switch активен' : 'Полный Kill Switch выключен или недоступен'}{entry.elapsed_ms == null ? '' : ` · ${Math.round(entry.elapsed_ms / 1000)} с`}</div>
          </div>
          <span className="note">{new Date(entry.at * 1000).toLocaleTimeString('ru-RU', { hour: '2-digit', minute: '2-digit', second: '2-digit' })}</span>
        </div>
    )) : [<div key="status" className="note" style={css('padding: 14px 0')}>{unavailable ? 'Служба не отдала журнал' : entries ? 'Пока нет записей' : 'Загружаю…'}</div>]}</Group>
  </>;
}

export function PrivacyCheck() {
  const { transport, toast } = useStore();
  const [report, setReport] = useState<IpReport>();
  const [pending, setPending] = useState(false);
  const [candidate, setCandidate] = useState('');
  const ip = normalizeHost(candidate);
  const addresses = (column: IpReport['direct'] | null) => [column?.ipv4, column?.ipv6].map((x) => x && normalizeHost(x)).filter(Boolean);
  const direct = report ? addresses(report.direct) : [];
  const vpn = report ? addresses(report.via_vpn) : [];
  const result = !ip || !report ? '' : direct.includes(ip) && vpn.includes(ip) ? 'Адрес одинаковый в обеих проверках. По нему нельзя определить маршрут WebRTC.'
    : direct.includes(ip) ? 'WebRTC видит прямой публичный IP. Возможна утечка.'
    : vpn.includes(ip) ? 'Адрес совпадает с выходом VPN. Проверьте и остальные публичные кандидаты.'
    : 'Адрес не совпал с измеренными. Маршрут WebRTC не определён.';
  const run = async () => {
    if (pending) return;
    setPending(true);
    setReport(undefined);
    try { setReport(await transport.call<IpReport>('ip_check')); }
    catch (e) { toast(errorText((e as ErrorInfo)?.code ?? 'unknown'), undefined, 'bad'); }
    finally { setPending(false); }
  };
  return <>
    <Cap>Проверка приватности</Cap>
    <Group>{[
      <div key="ip" style={formBody}>
        <ActionButton onClick={() => void run()} disabled={pending}>{pending ? 'Проверяем…' : 'Проверить IP, IPv6 и DNS'}</ActionButton>
        {report && <div role="status" className="note">
          <div>IPv4 через VPN · {report.via_vpn?.ipv4 ?? 'нет результата'}</div>
          <div>IPv4 напрямую · {report.direct.ipv4 ?? 'нет результата'}</div>
          <div>IPv6 через VPN · {report.via_vpn?.ipv6 ?? 'нет результата'}</div>
          <div>IPv6 напрямую · {report.direct.ipv6 ?? 'нет результата'}</div>
          <div>Утечка IPv6 · {report.ipv6_leak == null ? 'не определено' : report.ipv6_leak ? 'обнаружена' : 'не обнаружена в тесте'}</div>
          <div>DNS через VPN · {report.dns_protected == null ? 'не определено' : report.dns_protected ? 'подтверждено в тесте' : 'не подтверждено'}</div>
        </div>}
      </div>,
      <NavRow key="browser" title="Проверить WebRTC в браузере" sub="Откроется внешний тест" onClick={() => void transport.openUrl('https://browserleaks.com/webrtc').catch(() => toast('Не удалось открыть браузер', undefined, 'warn'))} />,
      <div key="candidate" style={formBody}>
        <input className="bm-field" aria-label="Публичный IP из теста WebRTC" placeholder="Публичный IP из WebRTC" value={candidate} onChange={(e) => setCandidate(e.target.value)} />
        {result && <div role="status" className="note">{result}</div>}
      </div>,
    ]}</Group>
  </>;
}
