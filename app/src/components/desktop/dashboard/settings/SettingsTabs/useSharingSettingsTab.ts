import { useState, useEffect, useCallback, useRef } from 'react';
import { invoke } from '@tauri-apps/api/core';
import { toast } from 'sonner';
import { useConfirm } from '../../../../../context/ConfirmContext';
import { useTranslation } from 'react-i18next';
import { ShareInfo } from '../../../../../types';
import { useActionScope } from '../../../../../hooks/useActionScope';
import { useSettingsSession } from './SettingsSession';

export function useSharingSettingsTab(ownerId: string | null, globalDomain: string) {
    const { active } = useSettingsSession();
    const { t } = useTranslation();
    const { confirm } = useConfirm();
    const [shares, setShares] = useState<ShareInfo[]>([]);
    const [refreshing, setRefreshing] = useState(false);
    const [copiedId, setCopiedId] = useState<string | null>(null);
    const captureShareScope = useActionScope(active ? ownerId : null);
    const shareRequest = useRef(0);

    const fetchShares = useCallback(async () => {
        const isCurrent = captureShareScope();
        if (!ownerId || !isCurrent()) return;
        const request = ++shareRequest.current;
        setRefreshing(true);
        try {
            const list = await invoke<ShareInfo[]>('cmd_list_shares', { ownerId });
            if (isCurrent() && request === shareRequest.current) setShares(list.filter(share => share.owner_id === ownerId));
        } catch (e) {
            if (isCurrent() && request === shareRequest.current) toast.error(t('settings.load_shares_failed', { error: e }));
        } finally {
            if (isCurrent() && request === shareRequest.current) setRefreshing(false);
        }
    }, [captureShareScope, ownerId, t]);

    useEffect(() => { void fetchShares(); }, [fetchShares]);

    const handleRevokeShare = async (id: string) => {
        const isCurrent = captureShareScope();
        if (!ownerId || !isCurrent() || !shares.some(share => share.id === id && share.owner_id === ownerId)) return;
        const ok = await confirm({
            title: t('settings.revoke_link_title'),
            message: t('settings.revoke_link_desc'),
            confirmText: t('settings.revoke'),
            variant: 'danger',
        });
        if (!ok || !isCurrent()) return;

        try {
            await invoke('cmd_revoke_share', { id, ownerId });
            if (!isCurrent()) return;
            toast.success(t('settings.link_revoked'));
            fetchShares();
        } catch (e) {
            if (isCurrent()) toast.error(t('settings.link_revoke_failed', { error: e }));
        }
    };

    const handleCopyShare = (id: string) => {
        const isCurrent = captureShareScope();
        const share = shares.find(s => s.id === id && s.owner_id === ownerId);
        if (!share || !isCurrent()) return;

        // The backend builds the loopback link with the port that is really bound.
        let link = share.link || `http://127.0.0.1:14201/d/${share.id}`;
        if (globalDomain.trim()) {
            link = `http://${globalDomain.trim()}/d/${share.id}`;
        }

        navigator.clipboard.writeText(link);
        setCopiedId(share.id);
        setTimeout(() => { if (isCurrent()) setCopiedId(null); }, 2000);
    };

    return {
        shares, refreshing, copiedId, fetchShares, handleRevokeShare, handleCopyShare
    };
}
