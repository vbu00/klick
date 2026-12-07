import { useState } from 'react';
import { useStore } from '../lib/store';
import type { TunOptions, TunResolver } from '../lib/types';
import { css } from './css';
import { ActionButton, BackBtn, Cap, FormRow, Group, H1, NavRow, ToggleRow } from './ui';
import { useWin } from './win';

const defaults: TunOptions = {
  stack: 'gvisor', mtu: null, dns_mode: 'fake_ip', direct_dns: 'auto',
  vpn_dns: 'auto', dns_ipv6: false, browser_tcp: false,
};
const resolvers: [TunResolver, string][] = [
  ['auto', 'Автоматически'], ['cloudflare', 'Cloudflare'], ['quad9', 'Quad9'], ['yandex', 'Яндекс'],
];

function Choice<T extends string>({ label, value, options, onChange }: { label: string; value: T; options: [T, string][]; onChange: (value: T) => void }) {
  return <FormRow label={label}>
    <select className="bm-field compact" value={value} onChange={(event) => onChange(event.target.value as T)}>
      {options.map(([key, title]) => <option key={key} value={key}>{title}</option>)}
    </select>
  </FormRow>;
}

export function TunSettings({ backLabel }: { backLabel: string }) {
  const { settings } = useStore();
  const win = useWin();
  if (!settings) return null;
  const saved = settings.tun_options ?? defaults;
  return <div style={css('display: flex; flex-direction: column; animation: pushin .32s cubic-bezier(.2,.7,.2,1)')}>
    <BackBtn label={backLabel} onClick={win.back} />
    <TunEditor key={JSON.stringify(saved)} saved={saved} />
  </div>;
}

function TunEditor({ saved }: { saved: TunOptions }) {
  const store = useStore();
  const [draft, setDraft] = useState(saved);
  const [mtu, setMtu] = useState(saved.mtu?.toString() ?? '');
  const [saving, setSaving] = useState(false);
  const mtuValue = mtu === '' ? null : Number(mtu);
  const valid = mtuValue === null || (Number.isInteger(mtuValue) && mtuValue >= 1280 && mtuValue <= 9000);
  const active = store.state?.vpn !== 'off';
  const change = <K extends keyof TunOptions>(key: K, value: TunOptions[K]) => setDraft((current) => ({ ...current, [key]: value }));
  const reset = (options: TunOptions) => { setDraft(options); setMtu(options.mtu?.toString() ?? ''); };
  const save = async () => {
    setSaving(true);
    try {
      if (await store.setPrefs({ tun_options: { ...draft, mtu: mtuValue } })) store.toast('Настройки TUN сохранены');
    } finally { setSaving(false); }
  };
  return <>
    <H1>Настройки TUN</H1>
    <Cap>Совместимость</Cap>
    <Group>
      {[
        <Choice key="stack" label="Сетевой стек" value={draft.stack} options={ [['gvisor', 'gVisor'], ['mixed', 'Смешанный'], ['system', 'Системный']] } onChange={(value) => change('stack', value)} />,
        <FormRow key="mtu" label="MTU">
          <input className="bm-field compact" type="number" min={1280} max={9000} step={1} placeholder="Автоматически" value={mtu} onChange={(e) => setMtu(e.target.value)} />
        </FormRow>,
        <ToggleRow key="tcp" title="Браузеры без QUIC" sub="Блокирует UDP на порту 443, чтобы браузер мог использовать TCP" on={draft.browser_tcp} onChange={(v) => change('browser_tcp', v)} />,
        <NavRow key="preset" title="Профиль совместимости" sub="gVisor, MTU 1280 и браузеры без QUIC" showChevron={false} onClick={() => reset({ ...draft, stack: 'gvisor', mtu: 1280, browser_tcp: true })} />,
      ]}
    </Group>
    <Cap>DNS</Cap>
    <Group>
      {[
        <Choice key="mode" label="Режим DNS" value={draft.dns_mode} options={ [['fake_ip', 'Fake IP'], ['redir_host', 'Реальные IP (redir-host)']] } onChange={(value) => change('dns_mode', value)} />,
        <Choice key="direct" label="DNS напрямую" value={draft.direct_dns} options={resolvers} onChange={(value) => change('direct_dns', value)} />,
        <Choice key="vpn" label="DNS через VPN" value={draft.vpn_dns} options={resolvers} onChange={(value) => change('vpn_dns', value)} />,
        <ToggleRow key="ipv6" title="IPv6-ответы DNS" sub="Разрешить ядру выдавать AAAA-записи для сайтов" on={draft.dns_ipv6} onChange={(v) => change('dns_ipv6', v)} />,
      ]}
    </Group>
    <div style={css('display: grid; gap: 8px; margin-top: 12px')}>
      {store.settings?.full_kill_switch && <div className="note">Полный Kill Switch отправляет DNS через VPN. Прямой DNS приостановлен.</div>}
      {active ? <div className="note">Отключите VPN, чтобы сохранить параметры.</div> : <div className="note">Параметры вступят в силу при следующем подключении в режиме TUN.</div>}
      {!valid && <div className="note" role="alert">MTU должен быть целым числом от 1280 до 9000.</div>}
      <Group style="padding: 0 16px">
        {[
          <NavRow key="reset" title="Восстановить значения по умолчанию" showChevron={false} onClick={() => reset(defaults)} />,
          active ? <NavRow key="disconnect" title="Отключить VPN" showChevron={false} onClick={() => void store.disconnect()} /> : null,
        ]}
      </Group>
      <ActionButton disabled={active || !valid || saving} onClick={() => void save()}>Сохранить параметры TUN</ActionButton>
    </div>
  </>;
}
