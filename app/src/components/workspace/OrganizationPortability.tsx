import { useEffect, useRef, useState } from 'react';
import { useTranslation } from 'react-i18next';
import { useQuery, useQueryClient } from '@tanstack/react-query';
import { invoke } from '@tauri-apps/api/core';
import { open, save } from '@tauri-apps/plugin-dialog';
import OrganizationPreviewGraph, { type OrganizationGraph } from './OrganizationPreviewGraph';
import { useConfirm } from '../../context/ConfirmContext';
import { useModalFocus } from '../../hooks/useModalFocus';

interface Preview {
    alreadyImported: boolean;
    revision: string;
    digest: string;
    added: number;
    identical: number;
    conflicts: string[];
    unresolved: number;
    organization: OrganizationGraph;
    collectionLabels: Record<string,string>;
    conflictLabels: Record<string,{local:string; incoming:string}>;
    scalarConflicts: Record<string,{local:boolean; incoming:boolean}>;
    totalRecords: number; totalConflicts: number; recordOffset: number; conflictOffset: number;
    nextRecordOffset: number | null;
}
interface PendingImport extends Preview { path: string; owner: string; recordHistory: number[] }
interface ImportResult { added: number; updated: number; retained: number; unresolved: number }
interface ImportHistory { digest: string; expiresAt: number; completed: boolean }
interface UndoPreview { revision: string; restorable: number; conflicts: string[]; completed: boolean }
interface UndoResult { restored: number; retained: number }


function organizationErrorKey(error: unknown) {
    const message = String(error);
    if (message.includes('ACCOUNT_MISMATCH')) return 'organization.error_account';
    if (/ACCOUNT_CHANGED|ACCOUNT_REQUIRED|ACCOUNT_UNAVAILABLE/.test(message)) return 'workspace.error_account';
    if (message.includes('PREVIEW_CHANGED')) return 'organization.error_preview';
    if (/UNDO_EXPIRED|UNDO_UNAVAILABLE/.test(message)) return 'organization.error_undo_expired';
    if (message.includes('DESTINATION_EXISTS')) return 'organization.error_destination';
    if (message.includes('SIZE_LIMIT')) return 'organization.error_size';
    if (/READER_REQUIRED|FORMAT_UNSUPPORTED/.test(message)) return 'organization.error_reader';
    if (message.includes('AUTH_FAILED')) return 'organization.error_auth';
    if (/WRITE_FAILED|SQLITE_FULL|ENOSPC|disk is full/i.test(message)) return 'workspace.error_storage';
    return 'organization.failed';
}

export default function OrganizationPortability({ ownerId }: { ownerId: string }) {
    const { t, i18n } = useTranslation();
    const { promptSecret, confirm } = useConfirm();
    const queryClient = useQueryClient();
    const history = useQuery({
        queryKey: ['organization-imports', ownerId],
        queryFn: async () => {
            const entries = await invoke<ImportHistory[]>('cmd_organization_imports', { ownerId });
            return Array.isArray(entries) ? entries : [];
        },
        retry: false,
    });
    const latestImport = history.data?.[0];
    const owner = useRef(ownerId);
    owner.current = ownerId;
    const secret = useRef('');
    const generation = useRef(0);
    const pageRequest = useRef(0);
    const [busy, setBusy] = useState(false);
    const [pending, setPending] = useState<PendingImport | null>(null);
    const [decisions, setDecisions] = useState<Record<string, string>>({});
    const [status, setStatus] = useState('');
    const [error, setError] = useState<string | null>(null);
    const panel = useRef<HTMLDivElement>(null);
    const close = () => { if (!busy) { secret.current = ''; setPending(null); setDecisions({}); } };
    useModalFocus(panel, close, Boolean(pending));
    useEffect(() => {
        generation.current++;
        setBusy(false);
        setError(null);
        secret.current = '';
        setPending(null);
        setDecisions({});
        setStatus('');
        return () => { generation.current++; secret.current = ''; };
    }, [ownerId]);

    const transfer = async (mode: 'export' | 'import') => {
        const expectedOwner = ownerId;
        const request = generation.current;
        setBusy(true);
        setError(null);
        setStatus('');
        try {
            const passphrase = await promptSecret({
                title: t(`organization.${mode}`),
                message: t('organization.description'),
                confirmEntry: mode === 'export',
                minBytes: mode === 'export' ? 12 : 1,
            });
            if (!passphrase || owner.current !== expectedOwner || generation.current !== request) return;
            if (mode === 'export') {
                const path = await save({ defaultPath: 'organization.tdorg', filters: [{ name: t('organization.file'), extensions: ['tdorg'] }] });
                if (!path || owner.current !== expectedOwner || generation.current !== request) return;
                await invoke('cmd_organization_export', { ownerId: expectedOwner, path, passphrase });
                if (owner.current === expectedOwner && generation.current === request) setStatus(t('organization.exported'));
            } else {
                const path = await open({ multiple: false, directory: false, filters: [{ name: t('organization.file'), extensions: ['tdorg'] }] });
                if (typeof path !== 'string' || owner.current !== expectedOwner || generation.current !== request) return;
                const preview = await invoke<Preview>('cmd_organization_preview', { ownerId: expectedOwner, path, passphrase });
                if (owner.current !== expectedOwner || generation.current !== request) return;
                secret.current = passphrase;
                setDecisions({});
                setPending({ ...preview, path, owner: expectedOwner, recordHistory: [] });
            }
        } catch (value) {
            if (owner.current === expectedOwner && generation.current === request) setError(t(organizationErrorKey(value)));
        } finally {
            if (owner.current === expectedOwner && generation.current === request) setBusy(false);
        }
    };
    const loadPage = async (recordOffset: number, conflictOffset: number) => {
        if (!pending || !secret.current || pending.owner !== ownerId) return;
        const expected = pending;
        const request = generation.current;
        const sequence = ++pageRequest.current;
        setBusy(true);
        setError(null);
        try {
            const next = await invoke<Preview>('cmd_organization_preview', { ownerId: expected.owner, path: expected.path, passphrase: secret.current, recordOffset, conflictOffset });
            if (owner.current !== expected.owner || generation.current !== request || pageRequest.current !== sequence) return;
            if (next.digest !== expected.digest || next.revision !== expected.revision) {
                secret.current = ''; setPending(null); setDecisions({});
                setError(t('organization.error_preview'));
                return;
            }
            const history = recordOffset > (expected.recordOffset ?? 0) ? [...expected.recordHistory, expected.recordOffset ?? 0]
                : recordOffset < (expected.recordOffset ?? 0) ? expected.recordHistory.slice(0, -1) : expected.recordHistory;
            setPending({ ...next, path: expected.path, owner: expected.owner, recordHistory: history });
        } catch (value) {
            if (owner.current === expected.owner && generation.current === request && pageRequest.current === sequence) {
                secret.current = ''; setPending(null); setDecisions({}); setError(t(organizationErrorKey(value)));
            }
        } finally {
            if (owner.current === expected.owner && generation.current === request && pageRequest.current === sequence) setBusy(false);
        }
    };
    const apply = async () => {
        if (!pending || pending.owner !== ownerId) return;
        const expected = pending;
        const request = generation.current;
        setBusy(true);
        setError(null);
        try {
            const result = await invoke<ImportResult>('cmd_organization_apply', {
                ownerId: expected.owner, path: expected.path, passphrase: secret.current,
                revision: expected.revision, digest: expected.digest, decisions,
            });
            if (owner.current !== expected.owner || generation.current !== request) return;
            secret.current = '';
            setPending(null);
            setStatus(expected.alreadyImported ? t('organization.already_imported') : `${t('organization.imported')} ${t('organization.result', { ...result })}`);
            await Promise.all([
                queryClient.invalidateQueries({ queryKey: ['workspace', expected.owner], exact: true }),
                queryClient.invalidateQueries({ queryKey: ['organization-imports', expected.owner], exact: true }),
            ]);
        } catch (value) {
            if (owner.current === expected.owner && generation.current === request) {
                secret.current = '';
                setPending(null);
                setError(t(organizationErrorKey(value)));
            }
        } finally {
            if (owner.current === expected.owner && generation.current === request) setBusy(false);
        }
    };
    const undoLatest = async () => {
        if (!latestImport) return;
        const expectedOwner = ownerId;
        const request = generation.current;
        setBusy(true);
        setError(null);
        try {
            const preview = await invoke<UndoPreview>('cmd_organization_undo_preview', { ownerId: expectedOwner, digest: latestImport.digest });
            if (owner.current !== expectedOwner || generation.current !== request) return;
            const accepted = await confirm({
                title: t('organization.undo'),
                message: t('organization.undo_description', { changes: preview.restorable, retained: preview.conflicts.length }),
                variant: 'info',
            });
            if (!accepted || owner.current !== expectedOwner || generation.current !== request) return;
            const result = await invoke<UndoResult>('cmd_organization_undo', { ownerId: expectedOwner, digest: latestImport.digest, revision: preview.revision });
            if (owner.current !== expectedOwner || generation.current !== request) return;
            setStatus(t('organization.undo_result', { ...result }));
            await Promise.all([
                queryClient.invalidateQueries({ queryKey: ['workspace', expectedOwner], exact: true }),
                queryClient.invalidateQueries({ queryKey: ['organization-imports', expectedOwner], exact: true }),
            ]);
        } catch (value) {
            if (owner.current === expectedOwner && generation.current === request) setError(t(organizationErrorKey(value)));
        } finally {
            if (owner.current === expectedOwner && generation.current === request) setBusy(false);
        }
    };
    const button = 'min-h-11 rounded-xl border border-telegram-border px-3 text-sm disabled:opacity-50';
    return <div className="space-y-2 border-t border-telegram-border pt-3">
        <div className="flex flex-wrap gap-2">
            <button type="button" disabled={busy || Boolean(pending)} onClick={() => void transfer('export')} className={button}>{t('organization.export')}</button>
            <button type="button" disabled={busy || Boolean(pending)} onClick={() => void transfer('import')} className={button}>{t('organization.import')}</button>
        </div>
        {latestImport && <div className="space-y-1">
            <button type="button" disabled={busy || Boolean(pending)} onClick={() => void undoLatest()} className={button}>{t('organization.undo')}</button>
            <p className="text-xs text-telegram-subtext">{t('organization.undo_until', { date: new Date(latestImport.expiresAt).toLocaleString(i18n.resolvedLanguage) })}</p>
        </div>}
        {status && <p role="status" className="text-xs text-telegram-subtext">{status}</p>}
        {error && <p role="alert" className="text-xs text-red-400">{error}</p>}
        {pending && <div className="fixed inset-0 z-[210] flex items-center justify-center bg-black/50 p-4">
            <div ref={panel} tabIndex={-1} role="dialog" aria-modal="true" aria-labelledby="organization-title" className="max-h-[90vh] w-full max-w-lg space-y-4 overflow-y-auto rounded-xl border border-telegram-border bg-telegram-surface p-5">
                <h2 id="organization-title" className="text-lg font-medium">{t('organization.import')}</h2>
                <p className="text-sm text-telegram-subtext">{t('organization.description')}</p>
                {pending.alreadyImported ? <p className="text-sm">{t('organization.already_imported')}</p> : <p className="text-sm">{t('organization.preview', { added: pending.added, identical: pending.identical, unresolved: pending.unresolved })}</p>}
                {pending.organization && <OrganizationPreviewGraph key={`${pending.digest}:${pending.recordOffset ?? 0}`} graph={pending.organization}
                    total={pending.totalRecords ?? (pending.organization.collections.length + pending.organization.searches.length + pending.organization.files.length)} offset={pending.recordOffset ?? 0}
                    nextOffset={pending.nextRecordOffset} previousOffset={pending.recordHistory[pending.recordHistory.length - 1]} labels={pending.collectionLabels ?? {}} disabled={busy}
                    onOffset={offset => void loadPage(offset, pending.conflictOffset ?? 0)} />}
                {!pending.alreadyImported && pending.conflicts.length > 0 && <div role="group" aria-label={t('organization.import')} className="space-y-3">
                    <p className="text-sm text-telegram-subtext">{t('organization.default_local')}</p>
                    {pending.conflicts.map(key => {
                        const labels = pending.conflictLabels?.[key];
                        const scalar = pending.scalarConflicts?.[key];
                        const name = labels?.incoming ?? `${t(key.startsWith('favorite:') ? 'common.favorites' : key.startsWith('pin:') ? 'common.pinned' : 'common.name')} ${key.slice(key.indexOf(':') + 1)}`;
                        return <div key={key} className="space-y-1 text-sm">
                            <label className="block space-y-1"><span className="block break-words">{name}</span>
                                <select disabled={busy} value={decisions[key] ?? 'local'} onChange={event => setDecisions({ ...decisions, [key]: event.target.value })} className="app-select min-h-11 w-full rounded-lg border border-telegram-border bg-telegram-bg px-3">
                                    <option value="local">{t('organization.local')}</option><option value="backup">{t('organization.backup')}</option>
                                    {(key.startsWith('collection:') || key.startsWith('search:')) && <option value="both">{t('organization.both')}</option>}
                                </select>
                            </label>
                            {labels && <p className="break-words text-xs text-telegram-subtext">{t('organization.local')}: {labels.local} · {t('organization.backup')}: {labels.incoming}</p>}
                            {scalar && <div className="flex flex-wrap gap-3 text-xs text-telegram-subtext">
                                <label className="inline-flex items-center gap-1"><input type="checkbox" checked={scalar.local} disabled />{t('organization.local')}</label>
                                <label className="inline-flex items-center gap-1"><input type="checkbox" checked={scalar.incoming} disabled />{t('organization.backup')}</label>
                            </div>}
                        </div>;
                    })}
                    {(pending.totalConflicts ?? pending.conflicts.length) > 50 && <div className="flex items-center justify-between gap-2 text-sm">
                        <button type="button" disabled={busy || !pending.conflictOffset} onClick={() => void loadPage(pending.recordOffset ?? 0, Math.max(0, (pending.conflictOffset ?? 0) - 50))} className={button}>{t('workspace.previous')}</button>
                        <span>{(pending.conflictOffset ?? 0) + 1}–{(pending.conflictOffset ?? 0) + pending.conflicts.length} / {pending.totalConflicts}</span>
                        <button type="button" disabled={busy || (pending.conflictOffset ?? 0) + pending.conflicts.length >= (pending.totalConflicts ?? 0)} onClick={() => void loadPage(pending.recordOffset ?? 0, (pending.conflictOffset ?? 0) + 50)} className={button}>{t('workspace.next')}</button>
                    </div>}
                </div>}
                <div className="flex gap-2">
                    <button type="button" disabled={busy} onClick={() => void apply()} className={button}>{busy ? t('common.loading') : t('common.confirm')}</button>
                    <button type="button" disabled={busy} onClick={close} className={button}>{t('common.cancel')}</button>
                </div>
            </div>
        </div>}
    </div>;
}
