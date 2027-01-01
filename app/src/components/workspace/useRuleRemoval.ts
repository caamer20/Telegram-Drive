import { useEffect, useRef } from 'react';
import { useTranslation } from 'react-i18next';
import { useConfirm } from '../../context/ConfirmContext';
import type { SavedSearch } from '../../services/workspace';
import { sanitizeDisplayName } from '../../utils/displayName';

// Smart folders and saved searches are aliases for the same local record.
export function useRuleRemoval(searches: SavedSearch[]) {
    const { t } = useTranslation();
    const { confirm } = useConfirm();
    const current = useRef(searches);
    current.current = searches;
    const controller = useRef<AbortController | null>(null);
    useEffect(() => () => controller.current?.abort(), []);

    return async (item: SavedSearch) => {
        controller.current?.abort();
        const guard = new AbortController();
        controller.current = guard;
        const confirmed = await confirm({
            title: t('v5Workspace.removeTitle'),
            message: t('v5Workspace.removeBody', { name: sanitizeDisplayName(item.name) }),
            confirmText: t('v5Workspace.removeConfirm'),
            cancelText: t('common.cancel'), variant: 'danger', signal: guard.signal,
        });
        return confirmed && !guard.signal.aborted && current.current.includes(item);
    };
}
