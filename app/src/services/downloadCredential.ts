import { invoke } from '@tauri-apps/api/core';
import type { FileEncryptionInfo } from '../types';
import type { SecretPromptOptions } from '../context/ConfirmContext';
import i18n from '../i18n';

type Prompt = (options: SecretPromptOptions) => Promise<string | null>;

/** The session being open does not prove that it can authenticate this document. */
export async function downloadCredential(
    identity: { ownerId?: string; messageId: number; folderId: number | null },
    prompt: Prompt,
    requireCurrent: () => void,
    batch?: { passphrase?: string; declined?: boolean },
    expectedMode?: string,
    selectedState?: FileEncryptionInfo['state'],
) {
    requireCurrent();
    const info = await invoke<FileEncryptionInfo>('cmd_get_file_encryption_info', identity);
    requireCurrent();
    const protectionMode = info.protection_mode;
    const expectedIdentity = info.document_identity;
    // The save dialog can outlive the document displayed in the file list.
    // A plain replacement must never inherit a protected selection.
    if (info.state === 'plain' && selectedState && selectedState !== 'plain') {
        throw new Error('[DOCUMENT_CHANGED]');
    }
    if (expectedMode && expectedMode !== 'standard' && expectedMode !== protectionMode) {
        throw new Error('[WRONG_KEY_OR_CORRUPT]');
    }
    if (info.state === 'plain') return { expectedIdentity, protectionMode, promptToken: undefined };
    if (info.state === 'encrypted_metadata_invalid') throw new Error('[ENCRYPTED_METADATA_INVALID]');
    if (info.state === 'encrypted_verifying') throw new Error('[ENCRYPTED_HEADER_PENDING]');
    if (info.state === 'encrypted_corrupt') throw new Error('[ENCRYPTED_HEADER_INVALID]');
    if (info.state === 'encrypted_unsupported_version') throw new Error('[ENCRYPTED_UNSUPPORTED_VERSION]');
    if (info.state === 'encrypted_unlocked' && (protectionMode === 'vault' || protectionMode === 'vault_and_passphrase')) {
        return { expectedIdentity, protectionMode, promptToken: undefined };
    }
    if (protectionMode === 'vault' && info.state === 'encrypted_locked') throw new Error('[VAULT_LOCKED]');
    if (protectionMode !== 'passphrase' && protectionMode !== 'vault_and_passphrase') throw new Error('[WRONG_KEY_OR_CORRUPT]');
    if (batch?.declined) return null;
    const passphrase = batch?.passphrase ?? await prompt({
        title: i18n.t('settings.encryption_mode_passphrase'),
        message: info.state === 'encrypted_key_missing' ? i18n.t('recovery263.vaultMismatch') : undefined,
        minBytes: 8,
    });
    requireCurrent();
    if (!passphrase) {
        if (batch) batch.declined = true;
        return null;
    }
    if (batch) batch.passphrase = passphrase;
    const promptToken = await invoke<string>('cmd_stage_file_passphrase', { passphrase });
    requireCurrent();
    return { expectedIdentity, protectionMode, promptToken };
}
