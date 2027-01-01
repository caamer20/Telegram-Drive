import type { TelegramFile, TelegramFolder } from '../../../types';
import { renameKind } from '../../../services/fileIdentity';
import { isPdfFile } from '../../../utils';
import { isPlaybackFile } from '../../../services/searchPolicy';

type FilePreviewAction = 'open' | 'play' | 'view_pdf' | 'preview';

interface FileActionDescriptor {
  isFolder: boolean;
  canShare: boolean;
  canMove: boolean;
  canRename: boolean;
  previewAction: FilePreviewAction;
}

export function describeFileActions(file: TelegramFile): FileActionDescriptor {
  const isFolder = file.type === 'folder';
  return {
    isFolder,
    canShare: !isFolder && !file.is_multipart,
    canMove: !isFolder,
    canRename: renameKind(file) !== null,
    previewAction: isFolder
      ? 'open'
      : isPdfFile(file.name)
        ? 'view_pdf'
        : isPlaybackFile(file)
          ? 'play'
          : 'preview',
  };
}

type FolderWithLegacyPeer = TelegramFolder & {
  chat?: { username?: string };
  channel?: { username?: string };
};

export function resolvePublicFolderUsername(
  file: TelegramFile,
  folders: TelegramFolder[] | undefined,
  activeFolderId: number | null | undefined,
): string | null {
  const origin = file.folder_id === undefined ? activeFolderId : file.folder_id;
  if (origin == null) return null;
  const folder = folders?.find(candidate => candidate.id === origin);
  const legacyFolder = folder as FolderWithLegacyPeer | undefined;
  return folder?.username ?? legacyFolder?.chat?.username ?? legacyFolder?.channel?.username ?? null;
}
