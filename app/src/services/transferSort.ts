export type TransferSortOrder = 'oldest' | 'newest';

interface DatedTransfer {
  id: string;
  createdAt?: number;
  queuePosition?: number;
}

function creationTime(item: DatedTransfer): number | undefined {
  return typeof item.createdAt === 'number' && Number.isFinite(item.createdAt) && item.createdAt > 0
    ? item.createdAt
    : undefined;
}

/** Display-only ordering. Never mutate the queue, which also controls scheduling. */
export function sortTransfers<T extends DatedTransfer>(items: readonly T[], order: TransferSortOrder): T[] {
  return [...items].sort((a, b) => {
    const aTime = creationTime(a);
    const bTime = creationTime(b);
    // Historical dates cannot be reconstructed for legacy entries; keep them last.
    if (aTime === undefined && bTime !== undefined) return 1;
    if (aTime !== undefined && bTime === undefined) return -1;
    if (aTime !== undefined && bTime !== undefined) {
      if (aTime !== bTime) return order === 'oldest' ? aTime - bTime : bTime - aTime;
      // Native uploads in a batch share a timestamp. Use the saved enqueue order.
      if (a.queuePosition !== b.queuePosition) {
        if (a.queuePosition === undefined) return 1;
        if (b.queuePosition === undefined) return -1;
        return order === 'oldest' ? a.queuePosition - b.queuePosition : b.queuePosition - a.queuePosition;
      }
    }
    // Legacy entries and equal positions retain their stable ID ordering.
    return a.id < b.id ? -1 : a.id > b.id ? 1 : 0;
  });
}
