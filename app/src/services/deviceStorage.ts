import { invoke } from '@tauri-apps/api/core';
import type { StorageInsightResult } from '../types';

type StorageCategoryId = 'kept' | 'previews' | 'thumbnails' | 'nativePreviews' | 'converted' | 'downloads' | 'staging';
export interface StorageCategory { id:StorageCategoryId; bytes:number; reclaimableBytes:number; fileCount:number; measured?:boolean }
export interface StorageLimits { previews:number; thumbnails:number; converted:number }
export interface StorageSnapshot { ownerId:string; categories:StorageCategory[]; freeBytes:number|null; limits:StorageLimits }
export type StorageView = 'large' | 'old' | 'duplicates';
export const LARGE_FILE_BYTES = 100 * 1024 * 1024;
export const OLD_FILE_DAYS = 365;

const nonnegative = (value: number) => Number.isSafeInteger(value) && value >= 0;
export async function readDeviceStorage(ownerId: string): Promise<StorageSnapshot> {
    const snapshot = await invoke<StorageSnapshot>('cmd_storage_read', { ownerId });
    if (snapshot?.ownerId !== ownerId || !Array.isArray(snapshot.categories)
        || (snapshot.freeBytes !== null && !nonnegative(snapshot.freeBytes))
        || ![snapshot.limits?.converted, snapshot.limits?.previews, snapshot.limits?.thumbnails].every(nonnegative)
        || snapshot.categories.some(item => item.measured !== false &&
            (![item.bytes, item.reclaimableBytes, item.fileCount].every(nonnegative) || item.reclaimableBytes > item.bytes))) {
        throw new Error('STORAGE_UNAVAILABLE');
    }
    return snapshot;
}

// Only aggregates enter the query cache. Never retain names, folders or hashes
// from this view, and never sum potentially overlapping views into a quota.
export async function readStorageSummary(ownerId: string, view: StorageView) {
    const result = await invoke<StorageInsightResult>('cmd_get_storage_insight', {
        ownerId, view, largeThresholdBytes: LARGE_FILE_BYTES, oldFileDays: OLD_FILE_DAYS,
    });
    if (!Array.isArray(result?.files) || !nonnegative(result.scanned_count)
        || !nonnegative(result.duplicate_groups) || typeof result.complete !== 'boolean'
        || result.files.some(file => !nonnegative(file.size))) throw new Error('STORAGE_UNAVAILABLE');
    return {
        scanned: result.scanned_count,
        complete: result.complete,
        groups: result.duplicate_groups,
        shown: result.files.length,
        bytes: result.files.reduce((sum, file) => sum + file.size, 0),
    };
}
export function clearDeviceStorage(ownerId:string,category:StorageCategoryId):Promise<void>{return invoke('cmd_storage_clear',{ownerId,category});}
export function saveStorageLimits(ownerId:string,limits:StorageLimits):Promise<void>{return invoke('cmd_storage_limits',{ownerId,limits});}
