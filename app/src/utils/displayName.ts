import type { TelegramFolder } from '../types';

/** Display only. Keep the original name for Telegram and file operations. */
export function sanitizeDisplayName(input: string): string {
    return input.replace(/[\u202A-\u202E\u2066-\u2069\u200E\u200F]/g, '');
}

/** Keep the channel distinct from Saved Messages and identically named folders, even when a long title is clipped. */
export function uploadDestinationLabel(folder: TelegramFolder, publicLabel: string): string {
    const username = folder.username?.replace(/^@/, '');
    const identifier = username && /^[a-zA-Z0-9_]+$/.test(username) ? `@${username}` : `#${folder.id}`;
    const visibility = folder.is_public || folder.username ? `${publicLabel} · ` : '';
    return `${visibility}${identifier} · ${sanitizeDisplayName(folder.name)}`;
}
