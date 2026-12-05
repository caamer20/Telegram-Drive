import { createContext } from 'react';
import type { ProfileStore } from '../services/accountProfiles';

export const AccountScope = createContext<ProfileStore | null>(null);

export function usesLegacyStore(profiles: ProfileStore | null) {
  return !profiles?.primary_owner || profiles.primary_owner === profiles.active_owner;
}
