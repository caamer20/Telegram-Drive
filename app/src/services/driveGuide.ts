import type { DriveGuideAccountProgress, DriveGuideFileRef, Settings } from '../types/settings';

export type DriveGuideRecovery = 'network' | 'backoff' | 'unlock' | 'source_missing' | 'storage' | 'interrupted' | 'verification' | 'other';

export function newDriveGuideProgress(startedAt = Date.now()): DriveGuideAccountProgress {
    return { startedAt, dismissed: false, downloaded: false, opened: false };
}

export function sameDriveGuideFile(left: DriveGuideFileRef | undefined, right: DriveGuideFileRef): boolean {
    return left?.folderId === right.folderId && left.messageId === right.messageId;
}

export function driveGuideProgressFor(settings: Settings, ownerId: string): DriveGuideAccountProgress | undefined {
    const progress = settings.driveGuideByAccount?.[ownerId];
    if (!progress || !Number.isFinite(progress.startedAt)) return undefined;
    return {
        startedAt: progress.startedAt,
        dismissed: progress.dismissed === true,
        uploadedFile: progress.uploadedFile && Number.isSafeInteger(progress.uploadedFile.messageId)
            ? { folderId: progress.uploadedFile.folderId ?? null, messageId: progress.uploadedFile.messageId }
            : undefined,
        downloaded: progress.downloaded === true,
        opened: progress.opened === true,
    };
}
