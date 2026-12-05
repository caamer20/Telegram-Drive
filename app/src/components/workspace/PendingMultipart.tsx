import { useState } from 'react';
import { useQuery, useQueryClient } from '@tanstack/react-query';
import { invoke } from '@tauri-apps/api/core';
import { useTranslation } from 'react-i18next';
import { useActionScope } from '../../hooks/useActionScope';
import { useConfirm } from '../../context/ConfirmContext';
import type { PendingMutation } from '../../services/multipart';
import { invalidateOwnedFileQueries } from '../../services/fileListRefresh';
import { userFacingError } from '../../services/userFacingError';

// These native receipts have no visible source manifest to right-click.
// Display identities only. Resuming is explicit and native rechecks the receipt.
export function PendingMultipart({ ownerId }: { ownerId: string }) {
    const { t } = useTranslation();
    const { confirm, promptSecret } = useConfirm();
    const capture = useActionScope(ownerId);
    const client = useQueryClient();
    const [busy, setBusy] = useState(false);
    const [error, setError] = useState<string>();
    const query = useQuery({
        queryKey: ['pending-multipart', ownerId],
        queryFn: () => invoke<PendingMutation[]>('cmd_pending_multipart', { ownerId }),
        retry: false,
        refetchOnMount: 'always',
    });
    if (!Array.isArray(query.data) || !query.data.length) return null;

    const retry = async (row: PendingMutation, message: string) => {
        const isCurrent = capture();
        if (!isCurrent() || busy) return;
        setBusy(true);
        setError(undefined);
        try {
            const accepted = await confirm({
                title: t('common.retry'), confirmText: t('common.retry'), message,
                variant: 'danger',
            });
            if (!accepted || !isCurrent()) return;
            const { manage } = await import('../../services/multipart');
            const source = { ownerId, folderId: row.source_folder_id, messageId: row.message_id };
            if (await manage(source, row.target_folder_id, row.action, promptSecret, isCurrent, row) && isCurrent()) {
                void invalidateOwnedFileQueries(client, ownerId);
                await query.refetch();
            }
        } catch (reason) {
            if (isCurrent()) setError(userFacingError(reason, t));
        } finally {
            if (isCurrent()) setBusy(false);
        }
    };
    const folder = (id: number | null) => id ?? t('common.saved_messages');
    return <section className="space-y-3">
        {query.data.map(row => {
            const source = `${folder(row.source_folder_id)} · #${row.message_id}`;
            const target = row.target_message_id == null ? '' : ` → ${folder(row.target_folder_id)} · #${row.target_message_id}`;
            const summary = `TDMP1 · ${t(row.action === 'move' ? 'files.move' : 'files.delete')} · ${source}${target}`;
            return <article className="flex items-center gap-3 rounded-xl border border-telegram-border p-3" key={source}>
                <bdi className="min-w-0 flex-1 text-sm">{summary}</bdi>
                <button type="button" className="quiet-control min-h-11 px-3" disabled={busy}
                    onClick={() => void retry(row, summary)}>{t('common.retry')}</button>
            </article>;
        })}
        {error && <p role="alert">{error}</p>}
    </section>;
}
