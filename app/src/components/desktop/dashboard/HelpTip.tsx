import { lazy, useState } from 'react';
import { createPortal } from 'react-dom';
import { useTranslation } from 'react-i18next';
import { CircleHelp } from 'lucide-react';
import { LazyFeatureBoundary } from '../../shared/LazyFeatureBoundary';

const Help = lazy(() => import('./HelpCenterDialog').then(module => ({ default: module.HelpCenterDialog })));
export type HelpTopic = 'empty' | 'partial' | 'paused' | 'settings' | 'offline' | 'storage';

// Accept only a fixed topic. No item, query, path or draft goes into Help.
export function HelpTip({ topic }: { topic: HelpTopic }) {
    const { t } = useTranslation();
    const [open, setOpen] = useState(false);
    const label = t('v5Storage.help');
    const title = {
        empty: t('v5Storage.empty'),
        partial: t('v5Storage.partial'),
        paused: t('v5Storage.paused'),
        settings: t('common.settings'),
        offline: t('workspace.tabs.offline'),
        storage: t('workspace.tabs.storage'),
    }[topic];
    const name = `${label} · ${title}`;
    return <>
        <button type="button" aria-label={name} aria-haspopup="dialog" title={name}
            className="quiet-control inline-flex min-h-8 items-center gap-1 px-2 text-xs text-app-accent"
            onClick={event => {
                event.stopPropagation();
                event.currentTarget.focus({ preventScroll: true });
                setOpen(true);
            }}>
            <CircleHelp className="h-4 w-4" aria-hidden="true" />{label}
        </button>
        {open && createPortal(<LazyFeatureBoundary>
            <Help topic={topic} title={name} onClose={() => setOpen(false)} />
        </LazyFeatureBoundary>, document.body)}
    </>;
}
