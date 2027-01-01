import { useEffect, useMemo, useRef, useState } from 'react';
import { createPortal } from 'react-dom';
import { invoke } from '@tauri-apps/api/core';
import { openUrl } from '@tauri-apps/plugin-opener';
import { ChevronLeft, ChevronRight, Copy, ExternalLink, Link2, Loader2, RefreshCw } from 'lucide-react';
import { useTranslation } from 'react-i18next';
import { toast } from 'sonner';
import { useActionScope } from '../../../hooks/useActionScope';
import { useModalFocus } from '../../../hooks/useModalFocus';
import { sanitizeDisplayName } from '../../../utils/displayName';
import { copyToClipboard } from '../../../utils/sharing';
import { Button, IconButton, SearchField } from '../../ui';

interface SavedLink {
    messageId: number;
    url: string;
    title: string | null;
    source: 'preview' | 'message' | 'caption';
    createdAt: number;
    thumbnail: string | null;
}

interface LinkPage {
    items: SavedLink[];
    nextBeforeId: number | null;
}

type Destination = SavedLink & { host: string; label: string };
type Failure = 'saved_links.offline' | 'activity.category_rate_limit' | 'saved_links.failed';

// Only display Telegram-supplied inline thumbnails. Even an invalid or missing
// preview must never trigger a visit to the site in the background.
function destination(item: SavedLink): Destination | null {
    try {
        const url = new URL(item.url);
        if (!['https:', 'http:'].includes(url.protocol) || url.username || url.password || !url.hostname) return null;
        const title = item.title ? sanitizeDisplayName(item.title).trim() : null;
        return {
            ...item, url: url.href, host: url.host, title,
            label: title || (url.pathname === '/' ? url.host : url.host + url.pathname),
            thumbnail: item.thumbnail?.startsWith('data:image/jpeg;base64,') ? item.thumbnail : null,
        };
    } catch {
        return null;
    }
}

function OpenLink({ link, onClose }: { link: Destination; onClose: () => void }) {
    const { t } = useTranslation();
    const panel = useRef<HTMLDivElement>(null);
    const [busy, setBusy] = useState(false);
    const capture = useActionScope(link.url);
    useModalFocus(panel, onClose);
    const open = async () => {
        const current = capture();
        if (busy || !current()) return;
        setBusy(true);
        try {
            await openUrl(link.url);
            if (current()) onClose();
        } catch {
            if (current()) {
                setBusy(false);
                toast.error(t('common.operation_failed'));
            }
        }
    };
    return (
        <div className="fixed inset-0 z-[220] flex items-center justify-center bg-black/50 p-4 backdrop-blur-sm"
            onClick={event => { if (event.target === event.currentTarget) onClose(); }}>
            <div ref={panel} role="dialog" aria-modal="true" aria-labelledby="link-heading" aria-describedby="link-destination"
                className="viewer-panel w-full max-w-md p-5 text-app-text">
                <h2 id="link-heading" className="text-lg font-semibold">{t('saved_links.confirm')}</h2>
                <div id="link-destination" className="mt-3 space-y-2">
                    {link.title && <p className="break-words text-ui text-app-text-secondary"><bdi>{link.title}</bdi></p>}
                    <p dir="ltr" className="break-all text-ui font-semibold">{link.host}</p>
                    <p dir="ltr" className="custom-scrollbar max-h-40 select-text overflow-auto break-all rounded-control border border-app-border bg-app-surface-sunken p-3 text-ui">{link.url}</p>
                </div>
                <div className="mt-5 flex justify-end gap-2">
                    <Button onClick={onClose}>{t('common.cancel')}</Button>
                    <Button variant="primary" disabled={busy} leadingIcon={<ExternalLink className="h-4 w-4" />} onClick={() => void open()}>{t('files.open')}</Button>
                </div>
            </div>
        </div>
    );
}

function LinkImage({ thumbnail, grid }: Pick<SavedLink, 'thumbnail'> & { grid: boolean }) {
    const [failed, setFailed] = useState(false);
    return (
        <div className={`flex shrink-0 items-center justify-center overflow-hidden bg-app-selected text-app-accent ${grid ? 'aspect-video w-full' : 'h-11 w-14 rounded-control'}`} aria-hidden="true">
            {thumbnail && !failed
                ? <img src={thumbnail} alt="" loading="lazy" className="h-full w-full object-cover" onError={() => setFailed(true)} />
                : <Link2 className="h-5 w-5" />}
        </div>
    );
}

interface SavedLinksProps {
    ownerId: string;
    connected: boolean;
    toolbar: HTMLDivElement;
    view: 'grid' | 'list';
}

export default function SavedLinks({ ownerId, connected, toolbar, view }: SavedLinksProps) {
    const grid = view === 'grid';
    const { t, i18n } = useTranslation();
    const [page, setPage] = useState<{ links: Destination[]; next: number | null } | null>(null);
    // Only the current page holds destinations. Back navigation refetches by cursor.
    const [cursors, setCursors] = useState<number[]>([]);
    const [reload, setReload] = useState(0);
    const [error, setError] = useState<Failure | null>(null);
    const [query, setQuery] = useState('');
    const [selected, setSelected] = useState<Destination | null>(null);
    const capture = useActionScope(ownerId);
    const date = useMemo(() => new Intl.DateTimeFormat(i18n.language, { dateStyle: 'medium' }), [i18n.language]);
    const beforeId = cursors[cursors.length - 1] ?? null;
    const navigate = (history: number[], keepFilter = false) => {
        if (!keepFilter) setQuery('');
        setPage(null);
        setCursors(history);
    };

    useEffect(() => {
        let active = true;
        setSelected(null);
        setError(null);
        setPage(null);
        if (!connected) {
            setQuery('');
            setError('saved_links.offline');
            return;
        }
        // Defer dispatch until the mounting effect has survived strict-mode cleanup.
        void Promise.resolve().then(async () => {
            if (!active) return;
            try {
                const result = await invoke<LinkPage>('cmd_list_saved_links', { ownerId, beforeId });
                if (!active) return;
                const next = result.nextBeforeId;
                if (next !== null && (!Number.isSafeInteger(next) || next <= 0 || (beforeId !== null && next >= beforeId))) {
                    throw new Error('SAVED_LINKS_INVALID_CURSOR');
                }
                const links = result.items.map(destination).filter((item): item is Destination => item !== null);
                setPage({ links, next });
            } catch (failure) {
                if (!active) return;
                setQuery('');
                const reason = String(failure);
                setError(reason.startsWith('TELEGRAM_COOLDOWN') ? 'activity.category_rate_limit'
                    : reason.startsWith('SAVED_LINKS_OFFLINE') ? 'saved_links.offline' : 'saved_links.failed');
            }
        });
        return () => { active = false; };
    }, [ownerId, beforeId, reload, connected]);

    const copy = async (link: Destination) => {
        const current = capture();
        try {
            await copyToClipboard(link.url);
            if (current()) toast.success(t('operations.link_copied'));
        } catch {
            if (current()) toast.error(t('common.operation_failed'));
        }
    };
    const busy = !page && !error;
    const term = query.trim().toLocaleLowerCase();
    const visible = page?.links.filter(link => !term || (link.label + ' ' + link.url).toLocaleLowerCase().includes(term));
    const next = page?.next;
    const paged = !!(cursors.length || next);
    return (
        <>
            {/* Only an explicit search of the following page carries this filter. */}
            {createPortal(<>
                <SearchField containerClassName="min-w-0 flex-1" aria-label={t('saved_links.filter')}
                    placeholder={t('saved_links.filter')} value={query} disabled={!page || (!page.links.length && !term && !page.next)}
                    onChange={event => setQuery(event.target.value)} />
                <IconButton label={t('saved_links.refresh')} disabled={busy || !connected}
                    onClick={() => { navigate([]); setReload(n => n + 1); }}>
                    <RefreshCw className="h-4 w-4" />
                </IconButton>
            </>, toolbar)}
            <div className="custom-scrollbar min-h-0 flex-1 overflow-auto px-3 lg:px-5" aria-busy={busy} key={beforeId ?? 'start'}>
                {busy && <div role="status" className="flex items-center justify-center gap-2 py-12 text-ui text-app-text-secondary">
                    <Loader2 className="h-4 w-4 animate-spin" />{t('common.loading')}
                </div>}
                {error && <div className="flex flex-col items-center gap-3 py-12 text-center text-ui text-app-text-secondary">
                    <p role="alert">{t(error)}</p>
                    {connected && <Button onClick={() => setReload(n => n + 1)}>{t('common.retry')}</Button>}
                </div>}
                {visible && !visible.length && <div role="status" className="flex flex-col items-center gap-3 py-12 text-center">
                    <Link2 aria-hidden="true" className="h-8 w-8 text-app-text-tertiary" />
                    <p className="text-ui font-medium text-app-text">{t(term || paged ? 'saved_links.no_matches' : 'saved_links.empty')}</p>
                </div>}
                <div className={grid ? 'grid grid-cols-[repeat(auto-fill,minmax(13.5rem,1fr))] gap-3 py-4' : ''}>
                    {visible?.map(link => (
                        <article key={JSON.stringify([link.messageId, link.url])} className={grid
                            ? 'overflow-hidden rounded-container border border-app-border bg-app-surface-raised'
                            : 'flex items-center gap-3 border-b border-app-border-subtle px-1 py-2.5 hover:bg-app-hover'}>
                            <LinkImage thumbnail={link.thumbnail} grid={grid} />
                            <div className={grid ? 'min-w-0 px-3 pt-3' : 'min-w-0 flex-1'}>
                                <h2 className="truncate text-ui font-semibold text-app-text" title={link.label}><bdi>{link.label}</bdi></h2>
                                <div className="mt-1 flex min-w-0 items-center gap-2 text-metadata text-app-text-secondary">
                                    {link.label !== link.host && <bdi dir="ltr" className="truncate">{link.host}</bdi>}
                                    {link.source === 'caption' && <span className="truncate">{t('saved_links.caption')}</span>}
                                </div>
                            </div>
                            <div className={`flex items-center gap-2 ${grid ? 'px-3 py-2' : ''}`}>
                                <time className="me-auto truncate text-metadata text-app-text-secondary" dateTime={new Date(link.createdAt * 1000).toISOString()}>{date.format(link.createdAt * 1000)}</time>
                                <IconButton label={t('saved_links.copy')} onClick={() => void copy(link)}><Copy className="h-4 w-4" /></IconButton>
                                <Button size="sm" onClick={() => setSelected(link)} trailingIcon={<ExternalLink className="h-3.5 w-3.5" />}>{t('files.open')}</Button>
                            </div>
                        </article>
                    ))}
                </div>
            </div>
            {paged && <nav aria-label={t('saved_links.tab')} className="flex flex-wrap items-center justify-between gap-2 border-t border-app-border-subtle px-4 py-2">
                <Button size="sm" disabled={busy || !cursors.length} onClick={() => navigate(cursors.slice(0, -1))}
                    leadingIcon={<ChevronLeft className="h-4 w-4 rtl:rotate-180" />}>{t('workspace.previous')}</Button>
                <span className="text-metadata tabular-nums text-app-text-secondary">{cursors.length + 1}</span>
                {term && next && <Button size="sm" onClick={() => navigate([...cursors, next], true)}>
                    {t('v5Storage.findNext')}
                </Button>}
                <Button size="sm" disabled={!next} onClick={() => { if (next) navigate([...cursors, next]); }}
                    trailingIcon={<ChevronRight className="h-4 w-4 rtl:rotate-180" />}>{t('workspace.next')}</Button>
            </nav>}
            {selected && <OpenLink link={selected} onClose={() => setSelected(null)} />}
        </>
    );
}
