import { useEffect, useState } from 'react';
import { listen } from '@tauri-apps/api/event';
import { Clock3 } from 'lucide-react';
import { useTranslation } from 'react-i18next';
import type { QueueItem, DownloadItem } from '../../types';
import { RetryTime, useRetryClock } from './RetryTime';

interface CooldownPayload {
    ownerId: string;
    waitKind: string;
    operation: string;
    retryAt: number;
    active: boolean;
}

function VisibleWait({ at }: { at: number }) {
    const { t } = useTranslation();
    const now = useRetryClock();
    if (at <= now) return null;
    return (
        <div className="pointer-events-none fixed left-1/2 top-3 z-[240] flex max-w-full -translate-x-1/2 items-center gap-2 rounded-full border border-app-warning/25 bg-app-surface-raised px-4 py-2 text-sm text-app-text shadow-xl">
            <Clock3 className="h-4 w-4 shrink-0 text-app-warning" />
            <span><span role="status">{t('activity.category_rate_limit')}</span> · <RetryTime at={at} /></span>
        </div>
    );
}

export function TelegramCooldownBanner({ownerId, uploads, downloads}: {
    ownerId: string; uploads: QueueItem[]; downloads: DownloadItem[];
}) {
    const [inline, setInline] = useState<Map<string,number>>(new Map());
    useEffect(() => {
        let disposed = false;
        const listener = listen<CooldownPayload>('telegram-cooldown', ({ payload }) => {
            if (disposed || payload.ownerId !== ownerId || !Number.isSafeInteger(payload.retryAt)) return;
            const key = payload.operation + '/' + payload.waitKind;
            setInline(previous => {
                const next = new Map(previous);
                if (payload.active) next.set(key, Math.max(next.get(key) ?? 0, payload.retryAt));
                else if (next.get(key) === payload.retryAt) next.delete(key);
                return next;
            });
        });
        return () => {
            disposed = true;
            void listener.then(stop => stop()).catch(() => {});
        };
    }, [ownerId]);
    // Persisted jobs also cover waits long enough to release their worker.
    let at = 0;
    for (const deadline of inline.values()) at = Math.max(at, deadline);
    for (const queue of [uploads, downloads]) {
        for (const job of queue) {
            if (job.ownerId === ownerId && job.status === 'cooldown' && job.errorCategory === 'rate_limit' && job.retryAt) {
                at = Math.max(at, job.retryAt);
            }
        }
    }
    return at ? <VisibleWait at={at} /> : null;
}
