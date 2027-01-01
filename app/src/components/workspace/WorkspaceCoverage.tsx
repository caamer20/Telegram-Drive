import { useTranslation } from 'react-i18next';
import type { useLocalFileSearch } from '../../hooks/useGlobalFileSearch';

export function WorkspaceCoverage({ search }: { search: ReturnType<typeof useLocalFileSearch> }) {
    const { t } = useTranslation();
    if (search.error) return <div role="alert" className="flex flex-wrap items-center gap-3 text-sm">
        {t('workspace.error_operation')}
        <button type="button" className="min-h-11 rounded-lg px-3 text-telegram-primary hover:bg-telegram-hover" onClick={search.loadMore}>{t('common.retry')}</button>
    </div>;
    const { reply } = search;
    if (!reply) return search.isSearching ? <p role="status" className="text-xs text-telegram-subtext">{t('common.loading')}</p> : null;
    return <p role="status" className="text-xs text-telegram-subtext">
        {t('v5Workspace.loaded', { loaded: search.results.length, total: reply.total })}
        {' · '}{reply.complete ? t('v5Workspace.complete') : t('v5Workspace.partial')}
        {reply.offline ? ` · ${t('settings.offline')}` : ''}
    </p>;
}
