import type { Settings } from '../types/settings';

export type SidebarMode = 'expanded' | 'compact' | 'hidden';
export type HomeSection = 'resume' | 'recent' | 'transfers';
export type DesktopLayout = {
  version: 1;
  density: 'classic' | 'compact' | 'comfortable';
  sidebarWidth: number;
  sidebarHidden: boolean;
  startup: 'recents' | 'home';
  sections: HomeSection[];
};

export const defaultLayout: DesktopLayout = {
  version: 1, density: 'classic', sidebarWidth: 240, sidebarHidden: false,
  startup: 'recents', sections: ['resume', 'recent', 'transfers'],
};

export function canEditLayout(raw: Settings['layoutV1']) {
  return raw?.version === undefined || raw.version === 1;
}

export function desktopLayout(raw: Settings['layoutV1']): DesktopLayout {
  if (!raw || !canEditLayout(raw)) return defaultLayout;
  const { sidebarWidth, density, sections } = raw;
  return {
    version: 1,
    density: density === 'compact' || density === 'comfortable' ? density : 'classic',
    sidebarWidth: Number.isInteger(sidebarWidth) && sidebarWidth >= 184 && sidebarWidth <= 360 ? sidebarWidth : 240,
    sidebarHidden: raw.sidebarHidden === true,
    startup: raw.startup === 'home' ? 'home' : 'recents',
    sections: Array.isArray(sections) && sections.length <= defaultLayout.sections.length
      && new Set(sections).size === sections.length && sections.every(id => defaultLayout.sections.includes(id))
      ? sections : defaultLayout.sections,
  };
}

export function sidebarMode(settings: Settings): SidebarMode {
  return desktopLayout(settings.layoutV1).sidebarHidden ? 'hidden' : settings.sidebarCollapsed ? 'compact' : 'expanded';
}

// Hiding is device-local. Only an explicit visible mode may change the
// pre-existing synced two-state preference.
export function layoutEdit(settings: Settings, mode: SidebarMode, draft = desktopLayout(settings.layoutV1)): Partial<Settings> {
  const updates: Partial<Settings> = {};
  if (canEditLayout(settings.layoutV1)) updates.layoutV1 = { ...draft, sidebarHidden: mode === 'hidden' };
  if (mode !== 'hidden' && settings.sidebarCollapsed !== (mode === 'compact')) updates.sidebarCollapsed = mode === 'compact';
  return updates;
}
