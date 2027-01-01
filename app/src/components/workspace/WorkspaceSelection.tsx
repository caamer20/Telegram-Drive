import { useState, type ReactNode, type RefObject } from 'react';
import { FolderPlus, Tag } from 'lucide-react';
import { useTranslation } from 'react-i18next';
import type { Collection, WorkspaceFile, WorkspaceMutation } from '../../services/workspace';
import { sanitizeDisplayName } from '../../utils/displayName';

const control = 'min-h-11 rounded-xl border border-telegram-border bg-telegram-surface px-3 text-sm disabled:opacity-40';

export function WorkspaceSelection({ container, files, collections, busy, onMutate, before, after, queue }: {
    container: RefObject<HTMLDivElement | null>;
    files: WorkspaceFile[];
    collections: Collection[];
    busy: boolean;
    onMutate: (mutation: WorkspaceMutation) => void;
    before?: ReactNode;
    after?: ReactNode;
    queue?: ReactNode;
}) {
    const { t } = useTranslation();
    const [target, setTarget] = useState('');
    const [tag, setTag] = useState('');
    const keys = files.map(file => file.key);
    const validTarget = collections.some(item => item.id === target);
    const assign = (add: boolean) => {
        if (!busy && validTarget && keys.length) onMutate({ type: 'assign', keys, collection: target, add });
    };
    const applyTag = (add: boolean) => {
        if (!busy && tag.trim() && keys.length) onMutate({ type: 'tag', keys, tag: tag.trim(), add });
    };
    if (!keys.length) return null;
    return <div ref={container} tabIndex={-1} className="space-y-3 rounded-2xl border border-telegram-primary/40 bg-telegram-primary/5 p-3">
        <details className="text-sm">
            <summary className="cursor-pointer font-medium">{t('workspace.selected_count', { count: keys.length })}</summary>
            <ul className="mt-1 max-h-32 overflow-auto ps-4">{files.map(file =>
                <li key={file.key}><bdi dir="auto">{sanitizeDisplayName(file.name)}</bdi></li>)}</ul>
        </details>
        <div className="flex flex-wrap gap-2">
            {before}
            <select aria-label={t('workspace.choose_collection')} value={validTarget ? target : ''} onChange={event => setTarget(event.target.value)} className={`app-select ${control} min-w-40 max-w-full`}>
                <option value="">{t('workspace.choose_collection')}</option>
                {collections.map(item => <option key={item.id} value={item.id} dir="auto">{sanitizeDisplayName(item.name)}</option>)}
            </select>
            <button type="button" disabled={!validTarget || busy} onClick={() => assign(true)} className={`${control} flex items-center gap-2`}>
                <FolderPlus className="h-4 w-4" />{t('workspace.add_to_collection')}
            </button>
            <button type="button" disabled={!validTarget || busy} onClick={() => assign(false)} className={control}>{t('workspace.remove_membership')}</button>
            {after}
        </div>
        <form className="flex flex-wrap gap-2" onSubmit={event => { event.preventDefault(); applyTag(true); }}>
            <input aria-label={t('workspace.tag_name')} placeholder={t('workspace.tag_name')} required maxLength={40} value={tag}
                onChange={event => setTag(event.target.value)} className={`${control} min-w-36 flex-1`} />
            <button disabled={busy || !tag.trim()} className={`${control} flex items-center gap-2`}><Tag className="h-4 w-4" />{t('workspace.add_tag')}</button>
            <button type="button" disabled={busy || !tag.trim()} onClick={() => applyTag(false)} className={control}>{t('workspace.remove_tag')}</button>
            {queue}
        </form>
        <p className="text-xs text-telegram-subtext">{t('workspace.collection_local')}</p>
    </div>;
}
