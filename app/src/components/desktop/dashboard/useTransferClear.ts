import { useLayoutEffect, useRef } from 'react';
import { useTranslation } from 'react-i18next';
import { toast } from 'sonner';
import { useConfirm } from '../../../context/ConfirmContext';
import { listDesktopTransfers, type ReviewedTerminalRecord, type TransferDirection } from '../../../services/desktopTransferEngine';
import { userFacingError } from '../../../services/userFacingError';

type TerminalRow = { id: string; status: string; persistencePending?: boolean };
export type SubmitTransferClear = (approvedRecords: readonly ReviewedTerminalRecord[]) => Promise<string[]> | void;

function review(rows: TerminalRow[]) {
  const records: ReviewedTerminalRecord[] = [];
  for (const {id, status, persistencePending} of rows) {
    if (!persistencePending && (status === 'completed' || status === 'failed' || status === 'cancelled')) {
      records.push([id, status]);
    }
  }
  records.sort(([a], [b]) => a < b ? -1 : a > b ? 1 : 0);
  return {
    completed: records.filter(([, status]) => status === 'completed').length,
    failed: records.filter(([, status]) => status === 'failed').length,
    cancelled: records.filter(([, status]) => status === 'cancelled').length,
    records,
  };
}

// Read the same owner/direction and persistence flags as the native command.
// A job may finish, be retried or be replaced while its confirmation is up.
export function useTransferClear(ownerId: string | undefined) {
  const { t } = useTranslation();
  const { confirm } = useConfirm();
  const pending = useRef<AbortController | null>(null);
  useLayoutEffect(() => () => {
    pending.current?.abort();
    pending.current = null;
  }, [ownerId]);

  return async (direction: TransferDirection, submit: SubmitTransferClear) => {
    if (!ownerId || pending.current) return;
    const controller = new AbortController();
    pending.current = controller;
    const { signal } = controller;
    const snapshot = async () => review((await listDesktopTransfers()).filter(row => row.direction === direction && row.ownerId === ownerId));
    try {
      let current = await snapshot();
      let changed = false;
      while (!signal.aborted && current.records.length) {
        if (current.failed || current.cancelled || changed) {
          const message = [
            changed && t('v5Activity.queueChanged'),
            t('v5Activity.clearScope'),
            t('v5Activity.clearCounts', {
              completed: current.completed, failed: current.failed, cancelled: current.cancelled,
            }),
          ].filter(Boolean).join('\n\n');
          const agreed = await confirm({
            signal, variant: 'danger', message,
            title: direction === 'upload' ? t('v5Activity.clearUploads') : t('v5Activity.clearDownloads'),
            confirmText: t('v5Activity.clearRecords'),
          });
          if (!agreed || signal.aborted) return;
          const latest = await snapshot();
          if (signal.aborted) return;
          if (JSON.stringify(latest.records) !== JSON.stringify(current.records)) {
            current = latest;
            changed = true;
            continue;
          }
        }
        try {
          await submit(current.records);
          return;
        } catch (error) {
          // Native checks again under the mutation lock. A stale approval
          // never authorizes a retry with different rows or statuses.
          if (signal.aborted || String(error) !== 'TRANSFER_QUEUE_CHANGED') throw error;
          current = await snapshot();
          changed = true;
        }
      }
    } catch (error) {
      if (!signal.aborted) toast.error(userFacingError(error, t));
    } finally {
      if (pending.current === controller) pending.current = null;
    }
  };
}
