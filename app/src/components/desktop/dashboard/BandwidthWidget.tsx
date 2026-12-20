import { useId } from 'react';
import { useTranslation } from 'react-i18next';
import { BandwidthStats } from '../../../types';
import { formatBytes } from '../../../utils';

interface BandwidthWidgetProps {
    bandwidth: BandwidthStats | null;
    onOpen?: () => void;
}

export function BandwidthWidget({ bandwidth, onOpen }: BandwidthWidgetProps) {
    const { t, i18n } = useTranslation();
    const description = useId();
    if (!bandwidth) return onOpen ? (
        <button type="button" onClick={onOpen} className="mt-1.5 w-full text-start text-metadata text-app-warning"
            aria-label={t('settings.weekly_quota') + ' · ' + t('transferLimits.accounting')}>
            {t('transferLimits.accounting')}
        </button>
    ) : null;
    const total = bandwidth.up_bytes + bandwidth.down_bytes;
    const held = bandwidth.reserved_bytes ?? 0;
    const limit = bandwidth.limit_bytes || 250 * 1024 ** 3;
    const monday = new Date(bandwidth.date + 'T00:00:00');
    monday.setDate(monday.getDate() + 7);
    const content = <span id={description} className="block space-y-1">
        <span className="flex justify-between gap-1">
            <span>{t('transferLimits.used')}</span>
            <bdi>{formatBytes(Math.max(0, total - held))} / {formatBytes(limit)}</bdi>
        </span>
        <span className="block h-1 w-full overflow-hidden rounded-full bg-app-border">
            <span className="block h-full rounded-full bg-app-accent" style={{ width: Math.min(100, total / limit * 100) + '%' }} />
        </span>
        {held > 0 && <span className="flex justify-between">{t('transferLimits.reserved')}<bdi>{formatBytes(held)}</bdi></span>}
        {Number.isFinite(+monday) && <span className="flex flex-wrap justify-between gap-1 text-badge">
            <span>{t('transferLimits.available')} <bdi>{formatBytes(Math.max(0, limit - total))}</bdi></span>
            <span>{t('transferLimits.reset', {date: monday.toLocaleDateString(i18n.language, { month: 'short', day: 'numeric' })})}</span>
        </span>}
    </span>;
    const style = 'mt-1.5 block w-full space-y-1 text-start text-metadata text-app-text-secondary';
    return onOpen
        ? <button type="button" className={style} onClick={onOpen} aria-describedby={description} aria-label={t('settings.weekly_quota')}>{content}</button>
        : <div className={style}>{content}</div>;
}
