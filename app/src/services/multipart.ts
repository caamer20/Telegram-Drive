import { invoke } from '@tauri-apps/api/core';
import type { SecretPromptOptions } from '../context/ConfirmContext';
import type { FileEncryptionInfo } from '../types/encryption';
import i18n from '../i18n';

type Action = 'move' | 'copy' | 'delete';
type Prompt = (options: SecretPromptOptions) => Promise<string | null>;
type Identity = { ownerId: string; messageId: number; folderId: number | null };

export interface PendingMutation {
    action: 'move' | 'delete';
    message_id: number;
    source_folder_id: number | null;
    target_folder_id: number | null;
    target_message_id: number | null;
}

// Moving or copying must reproduce every original slot on the NEW manifest.
// Reads and deletion only need one valid credential. Never reuse prompt handles.
export async function credential(
    identity: Identity, action: Action | 'export', prompt: Prompt, isCurrent: () => boolean,
): Promise<{ promptHandle?: string } | null> {
    if (!isCurrent()) return null;
    const info = await invoke<FileEncryptionInfo>('cmd_get_file_encryption_info', identity);
    if (!isCurrent()) return null;
    if (info.state === 'plain') return {};
    const mode = info.protection_mode;
    const rewrite = action === 'copy' || action === 'move';
    if (mode === 'vault' || mode === 'vault_and_passphrase') {
        const { is_unlocked } = await invoke<{ is_unlocked: boolean }>('cmd_get_vault_status');
        if (!isCurrent()) return null;
        if (!is_unlocked && (mode === 'vault' || rewrite)) throw new Error('[VAULT_LOCKED]');
        if (info.state !== 'encrypted_unlocked' && (mode === 'vault' || rewrite)) throw new Error('[WRONG_KEY_OR_CORRUPT]');
        if (is_unlocked && info.state === 'encrypted_unlocked' && (mode === 'vault' || !rewrite)) return {};
    } else if (mode !== 'passphrase') throw new Error('MULTIPART_UNAVAILABLE');
    const passphrase = await prompt({ title: i18n.t('settings.encryption_mode_passphrase') });
    if (!passphrase || !isCurrent()) return null;
    return { promptHandle: await invoke<string>('cmd_stage_file_passphrase', { passphrase }) };
}

export async function manage(
    source: Identity, targetFolderId: number | null, action: Action,
    prompt: Prompt, isCurrent: () => boolean, pending?: PendingMutation,
): Promise<boolean> {
    // During recovery only a durably committed target may supply the mode.
    const identity = pending?.target_message_id != null
        ? { ...source, folderId: targetFolderId, messageId: pending.target_message_id } : source;
    let secret;
    try {
        secret = await credential(identity, pending ? 'delete' : action, prompt, isCurrent);
    } catch (error) {
        // Only native deletion recovery can proceed with an absent manifest.
        if (pending?.action !== 'delete' || !/message not found/i.test(String(error))) throw error;
        secret = {};
    }
    if (!secret || !isCurrent()) return false;
    const args = { ownerId: source.ownerId, messageId: source.messageId, sourceFolderId: source.folderId, targetFolderId, ...secret };
    if (action === 'copy') await invoke('cmd_copy_multipart', args);
    else await invoke('cmd_manage_multipart', { ...args, action });
    // The native mutation committed. Callers separately check whether this view
    // may still issue more work or update its selection.
    return true;
}
