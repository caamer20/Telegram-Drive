import { sanitizeDisplayName } from '../../utils/displayName';
import { useEffect, useRef, useState } from 'react';
import { invoke } from '@tauri-apps/api/core';
import { open } from '@tauri-apps/plugin-dialog';
import { useTranslation } from 'react-i18next';
import { ExportResults, type ExportCheck } from '../shared/OfflineFileRecovery';
import type { OfflinePack } from '../../services/offlinePacks';
import type { WorkspaceFile } from '../../services/workspace';
import type { FileEncryptionInfo } from '../../types/encryption';
import { formatBytes } from '../../utils';
import { useConfirm } from '../../context/ConfirmContext';
import { useActionScope } from '../../hooks/useActionScope';

type Props = { ownerId: string; disabled: boolean } & (
    { pack: OfflinePack; selection?: never } | { selection: WorkspaceFile[]; pack?: never }
);

export default function ExportPackButton({ ownerId, pack, selection, disabled }: Props) {
    const { t } = useTranslation();
    const { confirm, promptSecret } = useConfirm();
    const capture = useActionScope(ownerId);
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
        const isCurrent = capture();
        const protectedParts = selection?.filter(file => file.is_multipart && file.encryption_state !== 'plain') ?? [];
        setPhase('choose');
        setError(undefined);
        setResult(undefined);
        try {
            if (protectedParts.length && !await confirm({
                title: t('file_export.export'), message: t('file_export.multipart_warning'),
                confirmText: t('settings.export'), variant: 'danger',
            })) return;
            if (!isCurrent()) return;
            if (protectedParts.length > 1) {
                // One export can consume at most one per-file handle. A batch
                // of protected manifests must be readable with the vault alone.
                for (const file of protectedParts) {
                    const info = await invoke<FileEncryptionInfo>('cmd_get_file_encryption_info', {
                        ownerId, messageId: file.id, folderId: file.folder_id ?? null,
                    });
                    if (!isCurrent()) return;
                    if (info.protection_mode === 'passphrase') {
                        setError('file_export.multipart_single_passphrase');
                        return;
                    }
                    if (info.protection_mode !== 'vault' && info.protection_mode !== 'vault_and_passphrase') {
                        setError('common.operation_failed');
                        return;
                    }
                    if (info.state !== 'encrypted_unlocked') {
                        setError(info.protection_mode === 'vault_and_passphrase'
                            ? 'file_export.multipart_single_passphrase' : 'activity.category_unlock');
                        return;
                    }
                }
            }
            const destination = await open({ directory: true, multiple: false });
            if (typeof destination !== 'string' || !isCurrent()) return;
            let promptToken: number | undefined;
            if (protectedParts.length === 1) {
                const { credential } = await import('../../services/multipart');
                const file = protectedParts[0];
                const identity = { ownerId, folderId: file.folder_id ?? null, messageId: file.id };
                const secret = await credential(identity, 'export', promptSecret, isCurrent);
                if (!secret || !isCurrent()) return;
                promptToken = secret.promptHandle;
            }
            const id = crypto.randomUUID();
            operation.current = id;
            setPhase('copy');
            const path = selection
                ? await invoke<string>('cmd_export_selected_files', {
                    ownerId, id, keys: selection.map(file => file.key), destination,
                    ...(protectedParts.length ? { allowPlaintextMultipart: true, promptToken } : {}),
                })
                : await invoke<string>('cmd_export_offline_pack', { ownerId, id, packId: pack!.id, destination });
            if (!isCurrent()) return;
            operation.current = null;
            setPhase('verify');
            const rows = await invoke<ExportCheck[]>('cmd_verify_file_export', { path });
            if (isCurrent()) setResult({ path, rows });
        } catch (reason) {
            if (isCurrent() && !String(reason).includes('CANCELLED')) {
                const storage = /INSUFFICIENT_SPACE|STORAGE_UNAVAILABLE|LOCAL_IO/.test(String(reason));
                setError(storage ? 'workspace.error_storage' : String(reason).includes('VAULT_LOCKED')
                    ? 'settings.vault_is_locked' : 'common.operation_failed');
            }
        } finally {
            if (isCurrent()) {
                operation.current = null;
                setPhase(undefined);
            }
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
                    <bdi dir="auto">{file.encryption_state === 'plain' ? sanitizeDisplayName(file.name) : t('settings.protected')}</bdi>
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
