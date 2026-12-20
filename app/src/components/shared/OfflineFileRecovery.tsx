import { useEffect, useRef, useState } from 'react';
import { useTranslation } from 'react-i18next';
import { invoke } from '@tauri-apps/api/core';
import { open, save } from '@tauri-apps/plugin-dialog';
import { useActionScope } from '../../hooks/useActionScope';
import { useModalFocus } from '../../hooks/useModalFocus';

export type ExportCheck = { file: string; status: 'verified' | 'changed' | 'missing' | 'unverified' | 'skipped'; reason?: 'missing' | 'changed' | 'unverified' };

type LocalItem = {kind:'text'|'image'|'location';value:string};

export function ExportResults({ rows, path }: { rows: ExportCheck[]; path: string }) {
    const { t } = useTranslation();
    const [view,setView] = useState<{name:string;item:LocalItem}>();
    const [error,setError] = useState(false);
    const [opening,setOpening] = useState(false);
    const request = useRef(0);
    useEffect(() => () => { request.current++; }, [path]);
    async function openItem(file:string) {
        const current = ++request.current;
        setOpening(true); setView(undefined); setError(false);
        try {
            const item=await invoke<LocalItem>('cmd_open_export_item',{path,file});
            if (request.current!==current) return;
            if (item.kind==='location') {
                const {revealItemInDir}=await import('@tauri-apps/plugin-opener');
                if (request.current===current) await revealItemInDir(item.value);
            } else setView({name:file,item});
        } catch { if (request.current===current) setError(true); }
        finally { if (request.current===current) setOpening(false); }
    }
    return <><ul className="max-h-52 overflow-auto text-sm">{rows.map((row, index) =>
        <li key={index} className="flex items-center justify-between gap-4 py-1"><bdi>{row.file}</bdi>
            <span>{t(`file_export.${row.status}`)}{row.reason && <> · {t(`file_export.${row.reason}`)}</>}</span>{row.status==='verified' && <button type="button" disabled={opening}
                className="quiet-control px-3 py-2" aria-label={t('files.open')+' '+row.file} onClick={() => void openItem(row.file)}>{t('files.open')}</button>}</li>)}</ul>
        {error && <p role="alert">{t('common.operation_failed')}</p>}
        {view && <section aria-label={view.name} className="max-h-64 overflow-auto">
            {view.item.kind==='text' ? <pre className="whitespace-pre-wrap break-words">{view.item.value}</pre> : <img src={view.item.value} alt={view.name} />}
            <button type="button" className="quiet-control px-3" onClick={() => setView(undefined)}>{t('common.close')}</button></section>}
    </>;
}

// Translate stable native codes only. Paths and native error details stay out of the UI.
function recoveryStatus(error: unknown): string {
    const message = error instanceof Error ? error.message : String(error);
    if (/^(KEY_OR_PASSPHRASE_INVALID|\[KeyRequired\])/.test(message)) return 'recovery263.invalidCredential';
    if (/^(INVALID_RECOVERY_BUNDLE|\[WrongKeyOrCorrupt\])/.test(message)) return 'action_errors.verify_bundle';
    if (/^(DESTINATION_EXISTS|LOCAL_IO: AlreadyExists)/.test(message)) return 'organization.error_destination';
    if (/^(LOCAL_IO: UnexpectedEof|\[(AuthFailed|Truncated|HeaderInvalid)\])/.test(message)) return 'activity.category_integrity';
    if (message.startsWith('[UnsupportedVersion]')) return 'protection_labels.newer_version';
    if (/^(LOCAL_IO|INVALID_DESTINATION|\[IoError\])/.test(message)) return 'activity.category_storage';
    return 'common.operation_failed';
}

export default function OfflineFileRecovery({ onClose }: { onClose: () => void }) {
    const { t } = useTranslation();
    const panel = useRef<HTMLDivElement>(null);
    const [source, setSource] = useState('');
    const [bundle, setBundle] = useState('');
    const [pass, setPass] = useState('');
    const [busy, setBusy] = useState(false);
    const [result,setResult] = useState<{path:string;rows:ExportCheck[]}>();
    const [status, setStatus] = useState('');
    const capture = useActionScope('offline-recovery');
    useModalFocus(panel, () => { if (!busy) onClose(); });
    const control = 'quiet-control min-h-11 border border-app-border px-3 py-2 text-sm';
    const choose = async () => { const value = await open({ multiple: false }); return typeof value === 'string' ? value : null; };
    const act = async (task: () => Promise<void>) => {
        setBusy(true); setResult(undefined); setStatus('');
        try { await task(); } catch (error) { setStatus(recoveryStatus(error)); }
        finally { setBusy(false); }
    };
    return <div className="fixed inset-0 z-[300] flex items-center justify-center bg-app-overlay p-4">
        <div ref={panel} role="dialog" aria-modal="true" aria-labelledby="offline-files-title" tabIndex={-1} className="quiet-raised max-h-[90vh] w-full max-w-lg space-y-4 overflow-auto p-5 text-app-text">
            <header className="flex items-center justify-between"><h2 id="offline-files-title">{t('common.offline_files')}</h2>
                <button type="button" disabled={busy} className={control} onClick={onClose}>{t('common.close')}</button></header>
            <button type="button" disabled={busy} className={control} onClick={() => void act(async () => {
                const isCurrent = capture();
                const path = await choose();
                if (path && isCurrent()) setResult({path,rows:await invoke<ExportCheck[]>('cmd_verify_file_export', { path })});
            })}>{t('file_export.verify')}</button>
            {result && <ExportResults key={result.path} {...result} />}
            <fieldset disabled={busy} className="space-y-3 border-t border-app-border-subtle pt-4">
                <legend>{t('file_export.recover')}</legend>
                <p className="text-sm text-app-text-secondary">{t('recovery263.credentialHelp')}</p>
                <button type="button" className={control} onClick={() => void act(async () => {
                    const path = await choose(); if (path) { setSource(path); setPass(''); }
                })}>{t('file_export.envelope')}</button>
                {source && <p className="break-all text-xs" dir="auto">{source}</p>}
                <button type="button" className={control} onClick={() => void act(async () => {
                    if (bundle) { setBundle(''); setPass(''); return; }
                    const path = await choose(); if (path) { setBundle(path); setPass(''); }
                })}>{bundle ? t('settings.clear') : t('file_export.bundle')}</button>
                {bundle && <p className="break-all text-xs" dir="auto">{bundle}</p>}
                <label className="block text-sm">{bundle ? t('settings.recovery_passphrase') : t('settings.encryption_mode_passphrase')}
                    <input className={control + ' block w-full'} autoComplete="off" type="password" value={pass} onChange={event => setPass(event.target.value)} /></label>
                <button type="button" disabled={!source || !pass} className={control} onClick={() => void act(async () => {
                    const isCurrent = capture();
                    const destination = await save();
                    if (!destination || !isCurrent()) return;
                    const secret = pass; setPass('');
                    await invoke('cmd_recover_local_file', { source, destination, bundle: bundle || null, passphrase: secret });
                    setStatus('file_export.verified');
                })}>{t('file_export.recover')}</button>
            </fieldset>
            <p role="status">{busy ? t('common.loading') : status && t(status)}</p>
        </div>
    </div>;
}
