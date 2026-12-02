import { useEffect, useRef, useState } from 'react';
import { invoke } from '@tauri-apps/api/core';
import { open } from '@tauri-apps/plugin-dialog';
import { useTranslation } from 'react-i18next';
import { ExportResults, type ExportCheck } from '../shared/OfflineFileRecovery';
import type { OfflinePack } from '../../services/offlinePacks';
import type { WorkspaceFile } from '../../services/workspace';
import { formatBytes } from '../../utils';

type Props = { ownerId: string; disabled: boolean } & (
    { pack: OfflinePack; selection?: never } | { selection: WorkspaceFile[]; pack?: never }
);

export default function ExportPackButton({ ownerId, pack, selection, disabled }: Props) {
    const { t } = useTranslation();
    const live = useRef(true);
    const operation = useRef<string | null>(null);
    const [phase, setPhase] = useState<'choose' | 'copy' | 'verify'>();
    const [error, setError] = useState<string>();
    const [limit, setLimit] = useState(50);
    const [result, setResult] = useState<{ path: string; rows: ExportCheck[] }>();

    useEffect(() => {
        live.current = true;
        return () => {
            live.current = false;
            const id = operation.current;
            operation.current = null;
            if (id) void invoke('cmd_cancel_file_export', { ownerId, id }).catch(() => {});
        };
    }, [ownerId]);

    const files = selection ?? pack!.files.map(item => item.file);
    const ready = selection ?? pack!.files.filter(item => item.status === 'ready').map(item => item.file);
    const ordinaryNames = ready.filter(file => file.encryption_state === 'plain')
        .map(file => file.name.normalize('NFC').toLowerCase());
    const duplicateNames = new Set(ordinaryNames).size < ordinaryNames.length;
    const estimatedBytes = ready.reduce((total, file) => total + file.size, 0);

    const exportFiles = async () => {
        if (phase) return;
        setPhase('choose');
        setError(undefined);
        setResult(undefined);
        try {
            const destination = await open({ directory: true, multiple: false });
            if (typeof destination !== 'string' || !live.current) return;
            const id = crypto.randomUUID();
            operation.current = id;
            setPhase('copy');
            const path = selection
                ? await invoke<string>('cmd_export_selected_files', { ownerId, id, keys: selection.map(file => file.key), destination })
                : await invoke<string>('cmd_export_offline_pack', { ownerId, id, packId: pack!.id, destination });
            if (!live.current) return;
            operation.current = null;
            setPhase('verify');
            const rows = await invoke<ExportCheck[]>('cmd_verify_file_export', { path });
            if (live.current) setResult({ path, rows });
        } catch (reason) {
            if (live.current && !String(reason).includes('CANCELLED')) {
                const storage = /INSUFFICIENT_SPACE|STORAGE_UNAVAILABLE|LOCAL_IO/.test(String(reason));
                setError(storage ? 'workspace.error_storage' : 'common.operation_failed');
            }
        } finally {
            operation.current = null;
            if (live.current) setPhase(undefined);
        }
    };

    const cancel = () => {
        const id = operation.current;
        if (id) void invoke('cmd_cancel_file_export', { ownerId, id })
            .catch(() => { if (live.current) setError('common.operation_failed'); });
    };

    return <div className="space-y-2">
        <button type="button" className="min-h-11 rounded-xl border border-telegram-border px-3 text-sm disabled:opacity-50"
            disabled={disabled || Boolean(phase) || !ready.length} onClick={() => void exportFiles()}>
            {t('file_export.export')} · {formatBytes(estimatedBytes)}
        </button>
        {files.length > 0 && <details className="text-sm">
            <summary className="cursor-pointer">{t('workspace.selected_count', { count: files.length })}</summary>
            <ol className="ms-6 max-h-40 list-decimal overflow-auto py-1">
                {files.slice(0, limit).map(file => <li key={file.key}>
                    <bdi>{file.encryption_state === 'plain' ? file.name : t('settings.protected')}</bdi>
                </li>)}
            </ol>
            {files.length > limit && <button type="button" className="quiet-control px-3" onClick={() => setLimit(limit + 50)}>
                {t('workspace.show_more')}
            </button>}
        </details>}
        {duplicateNames && <p className="text-sm">{t('file_export.duplicate_names')}</p>}
        {phase === 'copy' && <p role="status">{t('settings.exporting')}
            <button type="button" className="quiet-control px-3" onClick={cancel}>{t('common.cancel')}</button>
        </p>}
        {phase === 'verify' && <p role="status">{t('activity.status_verifying')}</p>}
        {error && <p role="alert">{t(error)}</p>}
        {result && <>
            <p className="break-all text-sm" dir="auto">{result.path}</p>
            <ExportResults key={result.path} {...result} />
        </>}
    </div>;
}
