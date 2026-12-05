// The profile commands and account-switched event use the native field names.
// Session and vault paths are deliberately not part of this UI contract.
export interface AccountProfile {
    owner_id: number;
    display_name: string;
    username: string | null;
    api_id: number;
}

export interface ProfileStore {
    primary_owner: number | null;
    active_owner: number | null;
    profiles: AccountProfile[];
}

// Remove directional overrides, isolates and line controls. Keep natural
// RTL text; each displayed identity is isolated from its surrounding labels.
const clean = (value: string) => value.replace(/[\p{Bidi_Control}\p{Cc}\u2028\u2029]/gu, '').trim();

export function profileLabel(profile: AccountProfile): string {
    const name = clean(profile.display_name);
    const username = clean(profile.username ?? '').replace(/^@+/, '');
    return [name, username && '@' + username].filter(Boolean).join(' ') || String(profile.owner_id);
}
