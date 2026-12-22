import type { TransferErrorCategory } from './transferActivity';

type Translate = (key: string, values?: Record<string, unknown>) => string;
interface Failure { reason?: string; error?: string; errorCategory?: TransferErrorCategory | null }

// Keep queue labels, Activity and the public diagnostic report on one allowlist.
const reasonKeys = {
  media_wait: 'transferLimits.media_wait',
  slow_mode: 'transferLimits.slow_mode',
  telegram_wait: 'activity.category_rate_limit',
  quota: 'transferLimits.quota',
  accounting: 'transferLimits.accounting',
  credentials: 'activity.category_unlock',
  unverified: 'recovery263.vaultMismatch',
} as const;

export type TransferReason = keyof typeof reasonKeys;

export function safeTransferReason(value: unknown): TransferReason | undefined {
  return typeof value === 'string' && Object.prototype.hasOwnProperty.call(reasonKeys, value)
    ? value as TransferReason : undefined;
}

// Older queue entries and transfers running before native persistence can carry
// only a message. Match known reasons without exposing paths or remote errors.
const reasons: [RegExp, string][] = [
  [/FILE_TOO_BIG|too large|2 GB|TelegramLimit/i, 'action_errors.file_limit'],
  [/^FLOOD_PREMIUM_WAIT(?:_\d+)?$/, 'transferLimits.media_wait'],
  [/^SLOWMODE_WAIT(?:_\d+)?$/, 'transferLimits.slow_mode'],
  [/^FLOOD_WAIT(?:_\d+)?$|^Telegram cooling down/i, 'activity.category_rate_limit'],
  [/^Weekly bandwidth limit/, 'transferLimits.quota'],
  [/^(?:Invalid bandwidth accounting|Bandwidth accounting|Unable to read bandwidth accounting|Bandwidth clock moved backward)/, 'transferLimits.accounting'],
  [/^\[(?:WRONG_KEY_OR_CORRUPT|WrongKeyOrCorrupt)\]/, 'recovery263.vaultMismatch'],
  [/passphrase required|credentials required|VAULT_LOCKED|KEY_REQUIRED/i, 'activity.category_unlock'],
  [/save this (upload|download) for background recovery/i, 'activity.category_persistence'],
  [/Wi-Fi/i, 'offlinePacks.waiting_wifi'],
  [/waiting for .*network/i, 'offlinePacks.waiting_network'],
  [/no space|disk full|storage is low|free storage|permission denied/i, 'activity.category_storage'],
  [/network|connection|timed out/i, 'activity.category_network'],
  [/not found|no such file/i, 'activity.category_source_missing'],
  [/integrity|verification failed/i, 'activity.category_integrity'],
  [/ACCOUNT_/, 'activity.category_account'],
];

export function transferError({ reason: code, error, errorCategory }: Failure, t: Translate): string {
  const safe = safeTransferReason(code);
  if (safe) return t(reasonKeys[safe]);
  const reason = reasons.find(([pattern]) => pattern.test(error ?? ''))?.[1];
  if (reason?.startsWith('transferLimits.') || reason?.startsWith('recovery263.')) return t(reason);
  if (errorCategory && /^(network|rate_limit|unlock|source_missing|storage|integrity|account|interrupted|persistence|cancelled)$/.test(errorCategory)) return t('activity.category_' + errorCategory);
  return t(reason ?? 'activity.category_other');
}
