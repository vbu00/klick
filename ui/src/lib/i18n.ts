// Тексты интерфейса. Служба присылает коды, окно переводит. Английский добавится отдельным словарём.

import { isMac } from './platform';
import type { ExitAction, Mode, Route, Routing, ServerDown, Target } from './types';

export const modeName: Record<Mode, string> = {
  tun: 'VPN (TUN)',
  sys_proxy: 'Системный прокси',
};

export const routingName: Record<Routing, string> = {
  all_vpn: 'VPN для всего',
  selected: 'VPN для выбранного',
};

/** Кнопки тумблера и заголовки списков. */
export const routingTitle: Record<Routing, string> = {
  all_vpn: 'VPN для всего',
  selected: 'VPN для выбранного',
};

export const routeName: Record<Route, string> = {
  vpn: 'через VPN',
  direct: 'напрямую',
  block: 'блок',
};

export const routeTitle: Record<Route, string> = {
  vpn: 'Через VPN',
  direct: 'Напрямую',
  block: 'Блок',
};

export const targetKind: Record<Target['kind'], string> = {
  service: 'сервис',
  program: 'программа',
  domain: 'сайт',
  ip: 'IP',
};

/** «Если сервер недоступен»: название, пояснение, приписка. */
export const serverDown: Record<ServerDown, { title: string; desc: string; hint?: string }> = {
  reconnect: {
    title: 'Ждать и переподключаться',
    desc: 'Три попытки за 15 секунд, потом уведомление «Сервер не отвечает». Дальше kl!ck проверяет раз в минуту и сам вернёт связь.',
    hint: 'По умолчанию',
  },
  next_working: {
    title: 'Переключиться на следующий рабочий',
    desc: 'Если сервер не ответил, kl!ck перейдёт на следующий сервер подключения, который отвечает.',
  },
  fastest: {
    title: 'Всегда самый быстрый',
    desc: 'kl!ck держится сервера с наименьшей задержкой и переходит на другой, когда тот становится быстрее.',
    hint: 'Сервер может меняться сам',
  },
};

/** «При выходе»: что делать с VPN. */
export const exitName: Record<ExitAction, string> = {
  ask: 'Спрашивать',
  disconnect: 'Отключать VPN',
  keep: 'Оставлять VPN работать',
};

/** Куда ведёт нажатие на уведомление Windows — таблица из навигации. */
export function noticeTarget(code: string): string | undefined {
  if (code === 'vpn.down' || code === 'vpn.restored' || code === 'server.switched') return 'servers';
  if (code.startsWith('sub.')) return 'card';
  if (code === 'neighbors.conflict') return 'neighbors';
  if (code === 'neighbors.browser_proxy') return 'browser_proxy';
  if (code.startsWith('killswitch.')) return 'killswitch';
  if (code === 'vpn.core_crashed' || code === 'update.failed') return 'log';
  if (code === 'update.available') return 'settings';
  return undefined;
}

/** Уведомления об обрывах можно выключить в настройках; о подписке, соседях и Kill Switch — нет. */
export const DROP_NOTICES = ['vpn.down', 'vpn.restored', 'server.switched'];

/** Причина из журнала ядра — коротко и понятно. Причина обрыва известна не всегда. */
export function failureReason(error: string): string {
  const e = error.toLowerCase();
  if (e.includes('timeout') || e.includes('deadline')) return 'нет ответа';
  if (e.includes('reset')) return 'сброс соединения';
  if (e.includes('refused')) return 'отказ сервера';
  if (e.includes('no such host') || e.includes('dns')) return 'имя не найдено';
  if (e.includes('eof') || e.includes('closed')) return 'обрыв';
  if (e.includes('unreachable')) return 'адрес недоступен';
  return 'ошибка соединения';
}

type Params = Record<string, unknown> | undefined;
const str = (v: unknown) => (v == null ? '' : String(v));

/** Текст ошибки по коду службы. */
export function errorText(code: string, params?: Params): string {
  switch (code) {
    case 'vpn.no_connection':
      return 'Сначала добавьте подключение';
    case 'core.start_failed':
      return 'Ядро не запустилось. Подробности — в журнале';
    case 'core.crashed':
      return 'Ядро падает при запуске. Подробности — в журнале';
    case 'sub.fetch_failed':
      return params?.reason === 'timeout' ? 'Панель подписки не ответила вовремя' : 'Не удалось скачать подписку';
    case 'sub.http_status':
      // 404 — ссылку удалили или заменили; 429 — слишком частые запросы.
      if (params?.status === 404) return 'Ссылка больше не действует — возьмите новую на странице подписки';
      if (params?.status === 429) return 'Панель просит подождать — попробуйте позже';
      return `Панель подписки ответила ошибкой ${str(params?.status)}`;
    case 'sub.not_subscription':
      return 'По ссылке открывается страница сайта, а не подписка';
    case 'sub.unknown_format':
      return 'Формат не распознан';
    case 'sub.no_servers':
      return 'В подписке нет серверов';
    case 'sub.refused':
      // Панель отказала и вместо серверов прислала заглушку; причина — её текст («Лимит устройств», «Срок вышел»…).
      return params?.reason ? `Панель не выдала серверы: ${str(params.reason)}` : 'Панель не выдала серверы';
    case 'input.unknown_format':
      return 'Ожидается https://… или vless://, vmess://, trojan://, ss://, hysteria2://';
    case 'input.bad_domain':
      return 'Такого домена не бывает';
    case 'input.bad_ip':
      return 'Нужен адрес или подсеть, например 149.154.160.0/20';
    case 'input.bad_path':
      return 'Нужна папка программы';
    case 'input.folder_too_broad':
      return 'Программа лежит в общей папке вроде «Загрузок». Перенесите её в отдельную папку';
    case 'input.unknown_service':
      return 'Такого сервиса нет в каталоге';
    case 'input.empty':
      return 'Введите сайт или IP';
    case 'list.bad_index':
    case 'list.not_found':
      return 'Правило уже удалено';
    case 'killswitch.full_requires_tun':
      return 'Для полной защиты выберите VPN (TUN) и режим «Всё, кроме исключений»';
    case 'killswitch.full_reconnect':
      return 'Фильтры защиты восстановлены. Подключитесь к VPN снова';
    case 'killswitch.full_endpoint':
      return 'В активном подключении нужен поддерживаемый VPN-сервер с числовым IP-адресом';
    case 'killswitch.full_disconnect_first':
      return 'Сначала отключите VPN, затем измените полный Kill Switch';
    case 'killswitch.full_unavailable':
      return 'Полная защита недоступна: проверьте службу Base Filtering Engine (BFE) в Windows';
    case 'killswitch.no_programs':
      return isMac ? 'Программа не найдена' : 'В папке нет программ (.exe)';
    case 'input.bad_tun_options':
      return 'Проверьте параметры TUN. MTU должен быть от 1280 до 9000.';
    case 'tun.disconnect_first':
      return 'Отключите VPN перед сохранением параметров TUN.';
    case 'vpn.tun_unavailable':
      return 'Адаптер TUN или ядро не ответили после перезапуска. Проверьте настройки TUN и журнал.';
    case 'input.bad_appearance':
      return 'Такой темы нет';
    case 'update.disabled':
      return 'Проверка обновлений включится, когда kl!ck опубликуют на GitHub';
    case 'update.unreachable':
      return 'GitHub не ответил. Проверьте интернет';
    case 'update.http_status':
    case 'update.bad_answer':
      return 'Не удалось узнать о новой версии';
    case 'update.none':
      return 'Обновлений нет';
    case 'speed.vpn_off':
      return 'Включите VPN — скорость меряется через сервер';
    case 'speed.busy':
      return 'Скорость уже меряется';
    case 'speed.failed':
      return 'Через сервер ничего не скачалось — он не отвечает или режет скорость';
    case 'update.unsigned':
      return 'Эта версия не подписана для обновления в один клик — скачайте её со страницы выпуска';
    case 'update.bad_signature':
      return 'Подпись обновления не прошла проверку — установка отменена';
    case 'update.download':
      return 'Не удалось скачать обновление. Проверьте интернет';
    case 'update.start_failed':
      return 'Установщик обновления не запустился';
    case 'update.busy':
      return 'Обновление уже ставится';
    case 'update.manual':
      return 'Здесь новая версия ставится вручную';
    case 'update.dev':
      return 'Служба для разработки не обновляется';
    case 'server.not_found':
      return 'Такого сервера больше нет в подписке';
    case 'list.duplicate':
      return 'Уже в списке';
    case 'conn.not_found':
      return 'Подключение не найдено';
    case 'conn.exists':
      return 'Уже добавлено';
    case 'conn.secret_missing':
      return 'Ссылка подключения потерялась — добавьте его заново';
    case 'conn.file_missing':
      return 'Файл подключения пропал — импортируйте его заново';
    case 'input.bad_language':
      return 'Такого языка нет';
    case 'storage.write_failed':
      return 'Не удалось сохранить настройки. Подробности — в журнале';
    case 'probe.start_failed':
      return 'Проверка не запустилась. Подробности — в журнале';
    case 'probe.timeout':
      return 'Проверка не уложилась в полторы минуты — попробуйте ещё раз';
    case 'probe.network_changed':
      return 'Во время проверки поменялась сеть или VPN — запустите её заново';
    case 'latency.network_changed':
      return 'Во время замера поменялась сеть — проверьте задержку ещё раз';
    case 'probe.share_unavailable':
      return 'Итоги проверки принимает только панель Mistgate, а эта подписка не с неё';
    case 'service.timeout':
      return 'Служба kl!ck долго не отвечает — попробуйте ещё раз';
    case 'proto.bad_request':
    case 'service.internal':
      return 'Внутренняя ошибка службы. Подробности — в журнале';
    case 'service.stopping':
    case 'service.unreachable':
      return 'Служба kl!ck не отвечает';
    default:
      return 'Что-то пошло не так';
  }
}

export interface NoticeText {
  title: string;
  text?: string;
  tone: 'ok' | 'warn' | 'bad' | 'dim';
}

/** Уведомление службы — в текст всплывающего сообщения. */
export function noticeText(code: string, params?: Params): NoticeText | null {
  switch (code) {
    case 'vpn.down':
      return { title: 'Сервер не отвечает', text: 'Проверяю снова раз в минуту', tone: 'warn' };
    case 'vpn.restored':
      return { title: 'Связь восстановлена', text: str(params?.server) || undefined, tone: 'ok' };
    case 'update.available':
      return { title: `Вышла kl!ck ${str(params?.version)}`, text: 'Обновить можно в один клик — в настройках', tone: 'ok' };
    case 'update.done':
      return { title: `kl!ck обновлён до ${str(params?.version)}`, text: 'Что нового — в «О kl!ck»', tone: 'ok' };
    case 'update.failed':
      return { title: 'Обновление не установилось', text: 'Работает прежняя версия. Подробности — в журнале', tone: 'bad' };
    case 'server.switched':
      return { title: 'Сервер сменён', text: str(params?.server), tone: 'ok' };
    case 'core.restarted':
      return { title: 'Ядро перезапущено', text: 'Соединение восстановлено', tone: 'dim' };
    case 'vpn.core_crashed':
      return { title: 'VPN остановлен', text: 'Ядро не запускается. Подробности — в журнале', tone: 'bad' };
    case 'killswitch.full_unavailable':
      return { title: 'Полный Kill Switch недоступен', text: 'Проверьте службу Base Filtering Engine (BFE) в Windows', tone: 'bad' };
    case 'killswitch.failed':
      return { title: 'Kill Switch не применился', text: 'Нужна служба kl!ck с правами системы', tone: 'bad' };
    case 'killswitch.partial':
      return { title: 'Kill Switch защитил не все программы', tone: 'warn' };
    case 'killswitch.no_proxy': {
      const names = Array.isArray(params?.names) ? (params?.names as string[]).join(', ') : '';
      return { title: `Без сети: ${names}`, text: 'Не использует системный прокси, а Kill Switch не пускает мимо VPN. Нужен режим VPN (TUN)', tone: 'warn' };
    }
    case 'killswitch.missing':
      return { title: 'Программа из Kill Switch не найдена', text: 'Удалили или переустановили в другую папку? Проверьте список', tone: 'warn' };
    case 'neighbors.conflict': {
      const names = Array.isArray(params?.names) ? (params?.names as string[]).join(', ') : '';
      return { title: `Мешает: ${names}`, text: 'Он перехватывает трафик режима VPN', tone: 'warn' };
    }
    case 'neighbors.browser_proxy': {
      const names = Array.isArray(params?.names) ? (params?.names as string[]).join(', ') : '';
      return { title: 'Браузер идёт мимо kl!ck', text: `Прокси браузера перехватило расширение: ${names}`, tone: 'warn' };
    }
    case 'sub.expired':
      return { title: 'Подписка закончилась', text: str(params?.name), tone: 'bad' };
    case 'sub.expiring':
      return { title: 'Подписка скоро закончится', text: str(params?.name), tone: 'warn' };
    case 'sub.traffic_out':
      return { title: 'Трафик подписки закончился', text: str(params?.name), tone: 'bad' };
    case 'sub.refused': {
      const name = str(params?.name);
      const reason = str(params?.reason);
      return { title: 'Панель не выдала серверы', text: name && reason ? `${name}: ${reason}` : name || reason || undefined, tone: 'warn' };
    }
    default:
      return null;
  }
}
