import type { DownloadItem, QueueItem } from '../types';
import type { DesktopTransferJob, TransferDirection } from './desktopTransferEngine';

export type TransferItem = QueueItem | DownloadItem;

export function needsAttention(item: TransferItem) {
  return Boolean(item.persistencePending)
    || ['error', 'paused', 'waiting_for_unlock', 'waiting_for_network', 'cooldown'].includes(item.status);
}

// Match TransferJob::queue_order, independent of the user's presentation sort.
function precedes(a: QueueItem, b: QueueItem) {
  const position = (a.queuePosition ?? Infinity) - (b.queuePosition ?? Infinity);
  const created = (a.createdAt ?? Infinity) - (b.createdAt ?? Infinity);
  return position ? position < 0 : created ? created < 0 : a.id < b.id;
}

export function blockingUpload(uploads: readonly QueueItem[]) {
  let head: QueueItem | undefined;
  let waiting = 0;
  for (const item of uploads) {
    if (!item.persistencePending && (item.status === 'success' || item.status === 'cancelled')) continue;
    if (!head || precedes(item, head)) head = item;
    if (item.status === 'pending' && !item.persistencePending) waiting++;
  }
  if (!head || !waiting || !needsAttention(head)) return null;
  return { id: head.id, waiting };
}

// Apply the same privacy rules to native events, queue rows and Activity.
// Some older records only carry the metadata flag. Explicit standard mode
// takes precedence over that preference, as in the native Activity projection.
export function isProtectedTransfer(item: TransferItem | DesktopTransferJob) {
  const mode = 'filename' in item ? item.protectionMode : item.protection?.mode;
  return (mode !== 'standard' && (mode != null || item.protectMetadata === true))
    || ['waiting_for_unlock', 'encrypting', 'decrypting'].includes(item.status);
}

export interface TransferTarget {
  direction: TransferDirection;
  id: string;
  ownerId: string;
}

export const focusTransferEvent = 'telegram-drive-focus-transfer';

export function focusTransfer(target: TransferTarget) {
  window.dispatchEvent(new CustomEvent(focusTransferEvent, { detail: target }));
}
