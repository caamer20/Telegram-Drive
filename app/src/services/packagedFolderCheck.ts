import { invoke } from '@tauri-apps/api/core';

// Only a validated, disposable launch requests one of these journeys.
// Dispatch through the production WebView before connecting or restoring a session.
export async function checkPackagedDispatch(probe: 'qr' | 'folder') {
  if (probe === 'qr') await checkQrDispatch();
  else await checkFolderDispatch();
  await invoke('cmd_get_startup_health', { packagedProbeReady: probe });
}

async function checkQrDispatch() {
  // Empty credentials stop before client initialization, but still exercise the
  // Windows dispatcher stack. A malformed invoke must never count as success.
  const credentials = { apiId: 0, apiHash: '' };
  const requests = [
    ['cmd_auth_qr_login', credentials, 'API Hash cannot be empty.'],
    ['cmd_auth_qr_poll', { ...credentials, attempt: 0 }, 'Telegram client is not initialized.'],
  ] as const;
  for (const [command, args, expected] of requests) {
    try {
      await invoke(command, args);
    } catch (error) {
      if (error === expected) continue;
      throw new Error(`Unexpected packaged response for ${command}`);
    }
    throw new Error(`Expected signed-out rejection for ${command}`);
  }
}

async function checkFolderDispatch() {
  const ownerId = '-1';
  const folderId = 1;
  const transferId = 'packaged-folder-check';
  const requests: [string, Record<string, unknown>][] = [
    ['cmd_get_files', { ownerId, folderId, requestId: transferId, forcePoll: true }],
    ['cmd_get_file_encryption_info', { ownerId, folderId, messageId: 1 }],
    ['cmd_scan_folders', { ownerId }],
    ['cmd_download_file', { req: { owner_id: ownerId, folder_id: folderId, message_id: 1, save_path: '' } }],
    ['cmd_upload_from_url', { ownerId, folderId, transferId, url: '' }],
    ['cmd_upload_file', { ownerId, folderId, transferId, path: '' }],
    ['cmd_export_selected_files', { ownerId, id: '00000000-0000-4000-8000-000000000001', keys: [], destination: '' }],
    ['cmd_list_saved_links', { ownerId, beforeId: null }],
  ];
  for (const [command, args] of requests) {
    try {
      await invoke(command, args);
    } catch (error) {
      if (typeof error === 'string' && error.startsWith('ACCOUNT_REQUIRED:')) continue;
      throw error;
    }
    throw new Error('Expected a signed-out packaged application');
  }
}
