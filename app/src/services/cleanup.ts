import { invoke } from '@tauri-apps/api/core';
import type { WorkspaceFile } from './workspace';

export interface Removal {
    id: string; key: string; file: WorkspaceFile; requestedAt: number; deleteAfter: number;
    status: 'pending' | 'deleting' | 'deleted' | 'restored' | 'failed'; error: string | null;
}
export interface CleanupOutcome { key: string; scheduled: boolean; error: string | null }
export function listRemovals(ownerId: string): Promise<Removal[]> { return invoke('cmd_cleanup_list', { ownerId }); }
export function scheduleRemoval(ownerId: string, keys: string[], retentionDays: number): Promise<CleanupOutcome[]> {
    return invoke('cmd_cleanup_schedule', { ownerId, keys, retentionDays });
}
export function restoreRemoval(ownerId: string, key: string): Promise<Removal> { return invoke('cmd_cleanup_restore', { ownerId, key }); }
export type CleanupView = 'duplicates' | 'large' | 'old';
type MatchKind = 'exact_hash' | 'name_and_size';
interface DuplicateGroup { match_kind: MatchKind; keys: string[] }
export interface CleanupGroup { matchKind?: MatchKind; files: WorkspaceFile[] }

function byNameAndSize(files: WorkspaceFile[]): CleanupGroup[] {
    const groups = new Map<string, WorkspaceFile[]>();
    for (const file of files) {
        const key = file.name.trim().toLowerCase() + ':' + file.size;
        const group = groups.get(key);
        if (group) group.push(file);
        else groups.set(key, [file]);
    }
    return [...groups.values()].filter(group => group.length > 1)
        .map(group => ({ matchKind: 'name_and_size', files: group }));
}

export async function cleanupDuplicates(ownerId: string, files: WorkspaceFile[]): Promise<CleanupGroup[]> {
    let groups: DuplicateGroup[];
    try {
        groups = await invoke('cmd_cleanup_duplicates', { ownerId });
    } catch (error) {
        // Older hosts can offer possible matches. A successful empty result
        // may mean that files with the same name and size have distinct hashes.
        if (/cmd_cleanup_duplicates.*not found|(?:unexpected|unknown) (?:native )?command:? cmd_cleanup_duplicates/i.test(String(error))) {
            return byNameAndSize(files);
        }
        throw error;
    }
    const byKey = new Map(files.map(file => [file.key, file]));
    const result: CleanupGroup[] = [];
    // Only show keys in the current snapshot. Never promote an ambiguous
    // result or a protected file to a verified plaintext match.
    for (const matchKind of ['exact_hash', 'name_and_size'] as const) {
        for (const group of groups) {
            if (group.match_kind !== matchKind) continue;
            const members = [...new Set(group.keys)].map(key => byKey.get(key))
                .filter((file): file is WorkspaceFile => !!file);
            if (members.length < 2 || members.some(file => file.size !== members[0].size)) continue;
            if (matchKind === 'exact_hash' && members.some(file =>
                (file.encryption_state ?? 'plain') !== 'plain' || (file.encryption?.state ?? 'plain') !== 'plain')) continue;
            if (matchKind === 'name_and_size' && members.some(file =>
                file.name.trim().toLowerCase() !== members[0].name.trim().toLowerCase())) continue;
            result.push({ matchKind, files: members });
            for (const file of members) byKey.delete(file.key);
        }
    }
    return result;
}

export function cleanupCandidates(files: WorkspaceFile[], view: 'large' | 'old', now = Date.now()): WorkspaceFile[] {
    if (view === 'large') return files.filter(file => file.size >= 100 * 1024 * 1024).sort((a, b) => b.size - a.size);
    return files.filter(file => Number.isFinite(Date.parse(file.created_at || '')) && Date.parse(file.created_at!) < now - 365 * 86_400_000).sort((a, b) => Date.parse(a.created_at!) - Date.parse(b.created_at!));
}
