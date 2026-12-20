import { useSyncExternalStore } from 'react';
import { useTranslation } from 'react-i18next';

// One timer for all visible retries. The scheduler owns dispatch and the
// displayed deadline never triggers a retry from JavaScript.
const ticks = new Set<() => void>();
let timer: number | undefined;
let now = Date.now();
function tick() {
  now = Date.now();
  ticks.forEach(update => update());
}
function subscribe(update: () => void) {
  ticks.add(update);
  if (ticks.size === 1) {
    now = Date.now();
    timer = window.setInterval(tick, 1000);
    document.addEventListener('visibilitychange', tick);
  }
  return () => {
    ticks.delete(update);
    if (!ticks.size) {
      window.clearInterval(timer);
      document.removeEventListener('visibilitychange', tick);
    }
  };
}
export function useRetryClock() {
  return useSyncExternalStore(subscribe, () => now);
}

export function RetryTime({ at }: { at: number }) {
  const { t, i18n } = useTranslation();
  const current = useRetryClock();
  if (!Number.isSafeInteger(at) || at <= 0 || at > 8640000000000000) return null;
  const date = new Date(at);
  const left = Math.ceil((at - current) / 1000);
  const pad = (n: number) => String(n).padStart(2, '0');
  const duration = left > 0 ? [Math.floor(left / 3600), pad(Math.floor(left / 60) % 60), pad(left % 60)].join(':') : '';
  return <time dateTime={date.toISOString()} className="tabular-nums">
    {t('activity.retry_at', { time: date.toLocaleString(i18n.language) })}
    {duration && <bdi aria-hidden="true" dir="ltr"> · {duration}</bdi>}
  </time>;
}
