import { invoke } from '@tauri-apps/api/core';
import { lazy, useEffect, useState } from 'react';
import { createPortal } from 'react-dom';
import { UserRound } from 'lucide-react';
import { useTranslation } from 'react-i18next';
import { profileLabel, type ProfileStore } from '../../../services/accountProfiles';
import { LazyFeatureBoundary } from '../../shared/LazyFeatureBoundary';

const AccountSwitcherMenu = lazy(() => import('./AccountSwitcherMenu'));

interface Props {
    ownerId?: string;
    collapsed?: boolean;
    onLogout?: () => void;
}

export function AccountTrigger({ ownerId, collapsed, onLogout }: Props) {
    const { t } = useTranslation();
    const [store, setStore] = useState<ProfileStore>();
    const [open, setOpen] = useState(false);
    useEffect(() => {
        let cancelled = false;
        void invoke<ProfileStore>('cmd_list_profiles').then(
            profiles => { if (!cancelled) setStore(profiles); },
            () => { if (!cancelled) setStore(undefined); },
        );
        return () => { cancelled = true; };
    }, [ownerId]);

    // No saved accounts on first login. Never show a stale identity on a
    // dashboard whose verified session does not match the profile index.
    if (!store?.profiles?.length || (ownerId && String(store.active_owner) !== ownerId)) return null;
    const active = store.profiles.find(row => row.owner_id === store.active_owner);
    const name = active && profileLabel(active);
    const title = [t('accounts.title'), name].filter(Boolean).join(' · ');
    return <>
        <button type="button" aria-label={title} title={title} aria-haspopup="dialog"
            aria-expanded={open} onClick={() => setOpen(true)}
            className="quiet-control flex h-9 w-full items-center justify-center gap-2 px-2 text-ui font-medium text-app-text">
            <UserRound className="h-4 w-4 shrink-0" aria-hidden="true" />
            {!collapsed && <bdi className="min-w-0 truncate">{name || t('accounts.title')}</bdi>}
        </button>
        {open && createPortal(
            <LazyFeatureBoundary>
                <AccountSwitcherMenu store={store} update={setStore} onClose={() => setOpen(false)} onLogout={onLogout} />
            </LazyFeatureBoundary>, document.body,
        )}
    </>;
}
