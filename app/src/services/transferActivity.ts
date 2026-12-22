import { type as osType, version as osVersion } from '@tauri-apps/plugin-os';
import { version as appVersion } from '../../package.json';
import { invoke } from '@tauri-apps/api/core';
import type { DesktopTransferJob, TransferDirection, TransferKind, TransferStatus } from './desktopTransferEngine';
import { safeTransferReason } from './transferError';

export type TransferErrorCategory = 'network' | 'rate_limit' | 'unlock' | 'source_missing' | 'storage' | 'integrity' | 'account' | 'interrupted' | 'persistence' | 'cancelled' | 'other';
export interface ActivityJob extends DesktopTransferJob {
  ownerId: string;
  errorCategory?: TransferErrorCategory | null;
  persistencePending?: boolean;
}
interface LegacyTransfer {
  id: string;
  filename: string;
  direction: TransferDirection;
  kind: TransferKind;
  status: TransferStatus;
  createdAt: number;
  totalBytes: number;
  canAdopt: boolean;
}
interface TransferActivitySnapshot {
  ownerId: string;
  totalJobs?: number;
  jobs: ActivityJob[];
  legacy: LegacyTransfer[];
}

export const protectedActivityMetadata = (job: DesktopTransferJob): boolean =>
  Boolean(job.protectionMode && job.protectionMode !== 'standard')
  || Boolean(job.protectMetadata && job.protectionMode !== 'standard')
  || ['waiting_for_unlock', 'encrypting', 'decrypting'].includes(job.status);

function projectActivityJob(job: ActivityJob): ActivityJob {
  const reason = safeTransferReason(job.reason);
  return protectedActivityMetadata(job) ? {
    ...job, reason, filename: '', path: undefined, url: undefined, savePath: undefined, tempZipPath: undefined,
    error: undefined, totalBytes: 0, transferredBytes: 0, speedBytesPerSec: 0,
  } : { ...job, reason };
}

export async function readTransferActivity(ownerId: string): Promise<TransferActivitySnapshot> {
  const snapshot = await invoke<TransferActivitySnapshot>('cmd_transfer_activity', { ownerId });
  if (snapshot.ownerId !== ownerId || snapshot.jobs.some(job => job.ownerId !== ownerId)) throw new Error('ACCOUNT_CHANGED');
  return { ...snapshot, jobs: snapshot.jobs.map(projectActivityJob) };
}
export const adoptLegacyTransfers = (ownerId: string, ids: string[], confirmedOwnership: boolean) => invoke<void>('cmd_transfer_adopt_legacy', { ownerId, ids, confirmedOwnership });
export const discardLegacyTransfers = (ownerId: string, ids: string[]) => invoke<void>('cmd_transfer_discard_legacy', { ownerId, ids });

const allowed = <T extends string>(value: T | null | undefined, values: readonly string[]): T | null => value && values.includes(value) ? value : null;

function reportOperatingSystem() {
  try {
    return {
      platform: allowed(osType(), ['windows', 'macos', 'linux']),
      version: osVersion().match(/^\d{1,5}(?:\.\d{1,10}){0,3}(?=$|[-+ ])/u)?.[0] ?? null,
    };
  } catch {
    return { platform: null, version: null };
  }
}

export function redactedTransferReport(snapshot: TransferActivitySnapshot, current: boolean): string {
  const jobs = snapshot.jobs.slice(0, 500);
  // Older backends return at most 500 rows and do not provide an exact total at the cap.
  const observed = snapshot.totalJobs;
  const total = typeof observed === 'number' && Number.isSafeInteger(observed) && observed >= snapshot.jobs.length
    ? observed : snapshot.jobs.length < 500 ? snapshot.jobs.length : null;
  const counts = { uploads: 0, downloads: 0, failed: 0 };
  for (const job of jobs) {
    if (job.direction === 'upload') counts.uploads++;
    if (job.direction === 'download') counts.downloads++;
    if (job.status === 'failed') counts.failed++;
  }
  return JSON.stringify({
    schemaVersion: 1,
    generatedAt: new Date().toISOString(),
    appVersion,
    operatingSystem: reportOperatingSystem(),
    coverage: { status: current && total === jobs.length ? 'complete' : 'partial', reported: jobs.length, total },
    counts,
    transfers: jobs.map(job => ({
      direction: allowed(job.direction, ["upload", "download"]),
      kind: allowed(job.kind, ["local_upload", "url_upload", "download"]),
      status: allowed(job.status, ["pending", "paused", "waiting_for_network", "cooldown", "downloading", "uploading", "encrypting", "decrypting", "verifying", "waiting_for_unlock", "completed", "failed", "cancelled"]),
      errorCategory: allowed(job.errorCategory, ["network", "rate_limit", "unlock", "source_missing", "storage", "integrity", "account", "interrupted", "persistence", "cancelled", "other"]),
      reason: safeTransferReason(job.reason) ?? null,
      retryAt: job.status === 'cooldown' && Number.isSafeInteger(job.retryAt) && job.retryAt! > 0 && job.retryAt! <= 8640000000000000 ? job.retryAt : null,
      progress: Number.isFinite(job.progress) ? Math.max(0, Math.min(100, job.progress)) : 0,
      persistencePending: Boolean(job.persistencePending),
    })),
  }, null, 2);
}
