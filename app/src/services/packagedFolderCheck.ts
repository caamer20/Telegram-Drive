import { invoke } from '@tauri-apps/api/core';

// Only the validated, empty packaged-test profile requests this journey.
// Dispatch through the full production handler on the actual WebView thread.
// The signed-out guard must run before any network request or file operation.
export async function checkFolderDispatch() {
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
  await invoke('cmd_get_startup_health', { folderIpcReady: true });
}
