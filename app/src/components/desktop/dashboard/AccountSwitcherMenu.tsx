import { invoke } from '@tauri-apps/api/core';
import { Check, Plus, X } from 'lucide-react';
import { useEffect, useRef, useState } from 'react';
import { useTranslation } from 'react-i18next';
import { useConfirm } from '../../../context/ConfirmContext';
import { useActionScope } from '../../../hooks/useActionScope';
import { useModalFocus } from '../../../hooks/useModalFocus';
import { profileLabel, type AccountProfile, type ProfileStore } from '../../../services/accountProfiles';
import { listDesktopTransfers } from '../../../services/desktopTransferEngine';
import { userFacingError } from '../../../services/userFacingError';

interface Props {
    store: ProfileStore;
    update: (profiles: ProfileStore) => void;
    onClose: () => void;
    onLogout?: () => void;
}

const action = 'quiet-control min-h-9 px-3 text-sm font-medium disabled:opacity-50';
const idle = new Set(['paused', 'completed', 'cancelled', 'failed', 'waiting_for_unlock']);

export default function AccountSwitcherMenu({ store, update, onClose, onLogout }: Props) {
    const { t } = useTranslation();
    const { confirm } = useConfirm();
    const panel = useRef<HTMLElement>(null);
    const running = useRef(false);
    const [busy, setBusy] = useState(false);
    const [ready, setReady] = useState(false);
    const disabled = busy || !ready;
    const [error, setError] = useState('');
    const capture = useActionScope(String(store.active_owner));
    const close = () => { if (!running.current) onClose(); };
    useModalFocus(panel, close);

    // Inactive sessions can be removed in another window without an
    // account-switched event. Confirm the list before enabling actions.
    useEffect(() => {
        let cancelled = false;
        void invoke<ProfileStore>('cmd_list_profiles').then(latest => {
            if (cancelled) return;
            if (latest.active_owner !== store.active_owner) throw new Error('ACCOUNT_CHANGED');
            update(latest);
            setReady(true);
        }).catch(reason => {
            if (!cancelled) setError(userFacingError(reason, t));
        });
        return () => { cancelled = true; };
    }, [store.active_owner, update, t]);

    async function run(operation: (current: () => boolean) => Promise<void>) {
        if (running.current || !ready) return;
        running.current = true;
        const current = capture();
        const trigger = document.activeElement;
        setBusy(true);
        setError('');
        try {
            await operation(current);
        } catch (reason) {
            if (current()) setError(userFacingError(reason, t));
        } finally {
            running.current = false;
            if (current()) {
                setBusy(false);
                requestAnimationFrame(() => {
                    if (!current()) return;
                    if (trigger instanceof HTMLElement && trigger.isConnected) trigger.focus();
                    else panel.current?.focus();
                });
            }
        }
    }

    function change(target?: AccountProfile) {
        void run(async current => {
            const label = t(target ? 'accounts.switch' : 'accounts.add');
            if (store.active_owner !== null) {
                const jobs = await listDesktopTransfers();
                if (!current()) return;
                if (jobs.some(job => !idle.has(job.status))) {
                    const accepted = await confirm({
                        title: label, message: t('accounts.pause'), confirmText: label, variant: 'info',
                    });
                    if (!accepted || !current()) return;
                }
            }
            // Native publishes account-switched after a successful swap.
            // The application remounts the entire account-specific subtree.
            if (target) await invoke('cmd_switch_profile', { ownerId: String(target.owner_id) });
            else await invoke('cmd_begin_add_profile');
            if (current()) onClose();
        });
    }

    function remove(target: AccountProfile) {
        void run(async current => {
            const accepted = await confirm({
                title: [t('accounts.remove'), profileLabel(target), target.owner_id].join(' · '),
                message: t(target.owner_id === store.primary_owner ? 'accounts.remove_primary' : 'accounts.remove_secondary'),
                confirmText: t('accounts.remove'), variant: 'danger',
            });
            if (!accepted || !current()) return;
            const remaining = await invoke<ProfileStore>('cmd_remove_profile', { ownerId: String(target.owner_id) });
            if (current()) update(remaining);
        });
    }

    return <div className="fixed inset-0 z-[100] flex items-center justify-center bg-app-overlay p-4" onClick={close}>
        <section ref={panel} role="dialog" aria-modal="true" aria-labelledby="profile-menu-title"
            aria-busy={busy || (!error && !ready)} tabIndex={-1} onClick={event => event.stopPropagation()}
            className="quiet-raised max-h-[90vh] w-full max-w-md space-y-3 overflow-y-auto p-4 text-app-text">
            <header className="flex items-center justify-between gap-2">
                <h2 id="profile-menu-title" className="text-base font-semibold">{t('accounts.title')}</h2>
                <button type="button" className="quiet-control p-2" disabled={busy}
                    aria-label={t('common.close')} onClick={close}><X aria-hidden="true" className="h-4 w-4" /></button>
            </header>
            {store.profiles.map(profile => {
                const active = store.active_owner === profile.owner_id;
                const name = profileLabel(profile);
                return <div role="group" key={profile.owner_id} aria-current={active || undefined}
                    aria-label={name + ' · ' + profile.owner_id} className="rounded-xl border border-app-border-subtle p-3">
                    <div className="flex items-center gap-2 text-sm font-medium">
                        {active && <Check className="h-4 w-4 shrink-0 text-app-accent" aria-hidden="true" />}
                        <bdi className="min-w-0 break-words">{name}</bdi>
                    </div>
                    <div className="mt-2 flex flex-wrap items-center gap-2">
                        <bdi className="flex-1 text-xs text-app-text-secondary">{profile.owner_id}</bdi>
                        {active ? onLogout && (
                            <button type="button" disabled={disabled} className={action + ' text-app-danger'}
                                onClick={() => void run(async () => { await onLogout(); })}>{t('common.sign_out')}</button>
                        ) : <>
                            <button type="button" disabled={disabled} className={action + ' text-app-accent'}
                                onClick={() => change(profile)}>{t('accounts.switch')}</button>
                            {store.active_owner !== null && (
                                <button type="button" disabled={disabled} className={action + ' text-app-danger'}
                                    onClick={() => remove(profile)}>{t('accounts.remove')}</button>
                            )}
                        </>}
                    </div>
                </div>;
            })}
            {error && <p role="alert" className="text-sm text-app-danger">{error}</p>}
            <button type="button" disabled={disabled || store.active_owner === null || store.profiles.length >= 5}
                onClick={() => change()} className={action + ' flex w-full items-center justify-center gap-2 text-app-accent'}>
                <Plus className="h-4 w-4" aria-hidden="true" />{t('accounts.add')}
            </button>
        </section>
    </div>;
}
