/** Display only. Keep the original name for Telegram and file operations. */
export function sanitizeDisplayName(input: string): string {
    return input.replace(/[\u202A-\u202E\u2066-\u2069\u200E\u200F]/g, '');
}
