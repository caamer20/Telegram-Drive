import { invoke } from '@tauri-apps/api/core';
import { listen, type UnlistenFn } from '@tauri-apps/api/event';
import type { DownloadItem, QueueItem } from '../types';
import type { DownloadCollisionPolicy, DownloadOutcome } from '../types/transfers';
import type { UploadDedupMode, VideoUploadMode } from '../types/settings';
import { safeTransferReason } from './transferError';

export type TransferDirection = 'upload' | 'download';
export type TransferKind = 'local_upload' | 'url_upload' | 'download';
export type TransferStatus =
    | 'pending'
    | 'paused'
    | 'waiting_for_network'
    | 'cooldown'
    | 'downloading'
    | 'uploading'
    | 'encrypting'
    | 'decrypting'
    | 'verifying'
    | 'waiting_for_unlock'
    | 'completed'
    | 'failed'
    | 'cancelled';

export interface DesktopTransferJob {
    persistencePending?: boolean;
    id: string;
    ownerId?: string | null;
    direction: TransferDirection;
    kind: TransferKind;
    status: TransferStatus;
    path?: string;
    url?: string;
    folderId: number | null;
    messageId?: number;
    expectedIdentity?: string;
    filename: string;
    savePath?: string;
    collisionPolicy?: DownloadCollisionPolicy;
    downloadOutcome?: DownloadOutcome;
    protectionMode?: string;
    protectMetadata?: boolean;
    dedupMode?: UploadDedupMode;
    videoUploadMode?: VideoUploadMode;
    videoFilenameCaption?: boolean;
    tempZipPath?: string;
    /** Set when another part of the app, such as Folder Sync, runs the transfer. */
    origin?: string;
    progress: number;
    transferredBytes: number;
    totalBytes: number;
    speedBytesPerSec: number;
    error?: string;
    reason?: string;
    errorCategory?: import('./transferActivity').TransferErrorCategory | null;
    retryAt?: number;
    queuePosition: number;
    revision: number;
    createdAt: number;
    updatedAt: number;
}

interface DesktopTransferRequest {
    id: string;
    ownerId?: string | null;
    direction: TransferDirection;
    kind: TransferKind;
    path?: string;
    url?: string;
    folderId: number | null;
    messageId?: number;
    expectedIdentity?: string;
    filename: string;
    savePath?: string;
    collisionPolicy?: DownloadCollisionPolicy;
    protectionMode?: string;
    promptToken?: string;
    protectMetadata?: boolean;
    dedupMode?: UploadDedupMode;
    videoUploadMode?: VideoUploadMode;
    videoFilenameCaption?: boolean;
    tempZipPath?: string;
    totalBytes?: number;
    initialStatus?: TransferStatus;
}

const uploadStatus = (status: TransferStatus): QueueItem['status'] => {
    if (status === 'completed') return 'success';
    if (status === 'failed') return 'error';
    return status;
};

const downloadStatus = (status: TransferStatus): DownloadItem['status'] => {
    if (status === 'completed') return 'success';
    if (status === 'failed') return 'error';
    if (status === 'uploading' || status === 'encrypting') return 'downloading';
    return status;
};

export const transferJobToUploadItem = (job: DesktopTransferJob): QueueItem => ({
    persistencePending: job.persistencePending,
    protectMetadata: job.protectMetadata,
    id: job.id,
    messageId: job.messageId && job.messageId > 0 ? job.messageId : undefined,
    origin: job.origin,
    createdAt: job.createdAt,
    queuePosition: job.queuePosition,
    ownerId: job.ownerId ?? undefined,
    path: job.path || job.filename,
    url: job.url,
    folderId: job.folderId,
    status: uploadStatus(job.status),
    error: job.error,
    reason: safeTransferReason(job.reason),
    errorCategory: job.errorCategory,
    retryAt: job.retryAt,
    progress: job.progress,
    uploadedBytes: job.transferredBytes,
    totalBytes: job.totalBytes,
    speedBytesPerSec: job.speedBytesPerSec,
    tempZipPath: job.tempZipPath,
    protection: job.protectionMode ? {
        mode: job.protectionMode as NonNullable<QueueItem['protection']>['mode'],
        protectMetadata: job.protectMetadata,
    } : undefined,
    dedupMode: job.dedupMode,
    videoUploadMode: job.videoUploadMode,
    videoFilenameCaption: job.videoFilenameCaption,
});

export const transferJobToDownloadItem = (job: DesktopTransferJob): DownloadItem => ({
    persistencePending: job.persistencePending,
    protectMetadata: job.protectMetadata,
    id: job.id,
    createdAt: job.createdAt,
    ownerId: job.ownerId ?? undefined,
    messageId: job.messageId || 0,
    expectedIdentity: job.expectedIdentity,
    filename: job.filename,
    folderId: job.folderId,
    status: downloadStatus(job.status),
    error: job.error,
    reason: safeTransferReason(job.reason),
    errorCategory: job.errorCategory,
    retryAt: job.retryAt,
    progress: job.progress,
    downloadedBytes: job.transferredBytes,
    totalBytes: job.totalBytes,
    speedBytesPerSec: job.speedBytesPerSec,
    savePath: job.savePath,
    collisionPolicy: job.collisionPolicy ?? 'keep_both',
    downloadOutcome: job.downloadOutcome,
    protectionMode: job.protectionMode as DownloadItem['protectionMode'],
});

export const uploadItemToTransferRequest = (item: QueueItem): DesktopTransferRequest => ({
    id: item.id,
    ownerId: item.ownerId,
    direction: 'upload',
    kind: item.url ? 'url_upload' : 'local_upload',
    path: item.url ? undefined : item.path,
    url: item.url,
    folderId: item.folderId,
    filename: item.path.split(/[\\/]/).pop() || item.path,
    protectionMode: item.protection?.mode,
    promptToken: item.protection?.promptToken,
    protectMetadata: item.protection?.protectMetadata,
    dedupMode: item.protection?.mode === 'standard' ? item.dedupMode ?? 'off' : 'off',
    videoUploadMode: item.videoUploadMode,
    videoFilenameCaption: item.videoFilenameCaption,
    tempZipPath: item.tempZipPath,
    totalBytes: item.totalBytes,
    initialStatus: normalizeInitialStatus(item.status),
});

export const downloadItemToTransferRequest = (item: DownloadItem): DesktopTransferRequest => ({
    id: item.id,
    ownerId: item.ownerId,
    direction: 'download',
    kind: 'download',
    folderId: item.folderId,
    messageId: item.messageId,
    expectedIdentity: item.expectedIdentity,
    filename: item.filename,
    savePath: item.savePath,
    collisionPolicy: item.collisionPolicy ?? 'keep_both',
    protectionMode: item.protectionMode,
    promptToken: item.promptToken,
    totalBytes: item.totalBytes,
    initialStatus: normalizeInitialStatus(item.status),
});

const normalizeInitialStatus = (status: QueueItem['status'] | DownloadItem['status']): TransferStatus => {
    if (status === 'success') return 'completed';
    if (status === 'error') return 'failed';
    if (status === 'uploading' || status === 'downloading' || status === 'encrypting'
        || status === 'decrypting' || status === 'verifying') return 'pending';
    return status;
};

export async function listDesktopTransfers(): Promise<DesktopTransferJob[]> {
    return invoke<DesktopTransferJob[]>('cmd_transfer_list');
}

export async function enqueueDesktopTransfers(
    requests: DesktopTransferRequest[],
): Promise<DesktopTransferJob[]> {
    if (requests.length === 0) return [];
    return invoke<DesktopTransferJob[]>('cmd_transfer_enqueue_many', { requests });
}

export async function configureDesktopTransferLimits(maxUploads: number, maxDownloads: number, strictUploadOrder: boolean) {
    await invoke('cmd_transfer_set_limits', {
        maxUploads: Math.max(1, maxUploads),
        maxDownloads: Math.max(1, maxDownloads),
        strictUploadOrder,
    });
}

export async function transferItemAction(
    action: 'pause' | 'resume' | 'cancel' | 'retry',
    id: string,
    ownerId?: string,
): Promise<DesktopTransferJob> {
    return invoke<DesktopTransferJob>(`cmd_transfer_${action}`, { id, ownerId });
}

/** Recheck strict failed-upload eligibility in the native mutation lock. */
export async function retryFailedUpload(id: string, ownerId: string, promptToken?: string): Promise<{ job: DesktopTransferJob; retried: boolean }> {
    return invoke<{ job: DesktopTransferJob; retried: boolean }>('cmd_transfer_retry_failed_upload', { id, ownerId, promptToken });
}

export async function transferBulkAction(
    action: 'pause' | 'resume' | 'cancel',
    direction: TransferDirection,
    ownerId?: string,
): Promise<DesktopTransferJob[]> {
    return invoke<DesktopTransferJob[]>(`cmd_transfer_${action}_all`, { direction, ownerId });
}

export type ReviewedTerminalRecord = readonly [id: string, status: 'completed' | 'failed' | 'cancelled'];

export async function clearTerminalTransfers(
    direction: TransferDirection,
    ownerId: string,
    approvedRecords: readonly ReviewedTerminalRecord[],
): Promise<string[]> {
    const includeFailedAndCancelled = approvedRecords.some(([, status]) => status !== 'completed');
    return invoke<string[]>('cmd_transfer_clear_terminal', { direction, includeFailedAndCancelled, ownerId, approvedRecords });
}

export async function supplyTransferPromptToken(id: string, promptToken: string, ownerId: string): Promise<void> {
    await invoke('cmd_transfer_supply_prompt_token', { id, promptToken, ownerId });
}

export async function listenToDesktopTransfers(
    onUpsert: (job: DesktopTransferJob) => void,
    onRemove: (id: string) => void,
): Promise<UnlistenFn> {
    // Subscribe to removals first. An upsert arriving between the two
    // registrations must not survive a removal that nobody could observe.
    const unlistenRemove = await listen<string>('transfer-removed', event => {
        onRemove(event.payload);
    });
    let unlistenUpsert: UnlistenFn;
    try {
        unlistenUpsert = await listen<DesktopTransferJob>('transfer-upserted', event => {
            onUpsert(event.payload);
        });
    } catch (error) {
        unlistenRemove();
        throw error;
    }
    return () => {
        unlistenUpsert();
        unlistenRemove();
    };
}
