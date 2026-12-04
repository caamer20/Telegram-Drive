// ── Theme Engine ────────────────────────────────────────────────────
// Core types and runtime utilities for the custom theme system.

export interface ThemeColorPalette {
  bg: string;
  surface: string;
  primary: string;
  secondary: string;
  text: string;
  subtext: string;
  border: string;
  hover: string;
}

export interface CustomTheme {
  id: string;
  name: string;
  isDark: boolean;
  palette: ThemeColorPalette;
  isBuiltin?: boolean;
  shortHex?: Partial<Record<keyof ThemeColorPalette, boolean>>;
}

const STYLE_ID = 'dynamic-theme';

function parseHex(color: string): [number, number, number] | null {
  const value = color.trim().match(/^#([0-9a-f]{6})$/i)?.[1];
  if (!value) return null;
  return [0, 2, 4].map(offset => parseInt(value.slice(offset, offset + 2), 16)) as [number, number, number];
}

// Base tokens from App.css, with opaque equivalents for the quiet separators.
const dark: ThemeColorPalette = {
  bg: '#101114', surface: '#1b1c20', primary: '#2aabee', secondary: '#63a9ff',
  text: '#f7f7f5', subtext: '#b2b3ba', border: '#323336', hover: '#28282c',
};
const light: ThemeColorPalette = {
  bg: '#f5f5f2', surface: '#fbfbf9', primary: '#0e78ad', secondary: '#2479c8',
  text: '#1b1c1f', subtext: '#5d6068', border: '#e5e5e3', hover: '#f0f0ee',
};

function parseRgb(value: string): [number, number, number, number] | null {
  const match = /^(rgb|rgba)\( *(\d{1,3}) *, *(\d{1,3}) *, *(\d{1,3}) *(?:, *(0|1|0?\.\d+|1\.0+) *)?\)$/i.exec(value);
  if (!match || (match[1].toLowerCase() === 'rgba') !== (match[5] !== undefined)) return null;
  const [, , r, g, b, a = '1'] = match;
  return Math.max(+r, +g, +b) <= 255 ? [+r, +g, +b, +a] : null;
}

function sanitizeCssColor(value: string, fallback: string): string {
  return typeof value === 'string' && (/^#[0-9a-f]{6}$/i.test(value) || parseRgb(value)) ? value : fallback;
}

export function sanitizePalette(palette: ThemeColorPalette, isDark: boolean): ThemeColorPalette {
  const safe = { ...(isDark ? dark : light) };
  for (const key of Object.keys(safe) as (keyof ThemeColorPalette)[]) {
    safe[key] = sanitizeCssColor(palette[key], safe[key]);
  }
  return safe;
}

// Older editor versions stored the three-digit spelling in the palette.
export function expandShortHex(input: string): string {
  return /^#[a-f0-9]{3}$/i.test(input) ? '#' + input.slice(1).replace(/./g, '$&$&') : input;
}

function over(color: string, background: string): string {
  const rgba = parseRgb(color);
  if (!rgba || rgba[3] === 1) return color;
  const base = parseHex(background) ?? parseRgb(background);
  if (!base) return color;
  const channels = [0, 1, 2].map(i => Math.round(base[i] + rgba[3] * (rgba[i] - base[i])));
  return `rgb(${channels.join(',')})`;
}

function relativeLuminance(color: string): number | null {
  const rgb = parseHex(color) ?? parseRgb(color);
  if (!rgb) return null;
  const linear = rgb.slice(0, 3).map(value => {
    const channel = value / 255;
    return channel <= 0.03928 ? channel / 12.92 : Math.pow((channel + 0.055) / 1.055, 2.4);
  });
  return 0.2126 * linear[0] + 0.7152 * linear[1] + 0.0722 * linear[2];
}

export function contrastRatio(foreground: string, background: string): number {
  const foregroundLuminance = relativeLuminance(foreground);
  const backgroundLuminance = relativeLuminance(background);
  if (foregroundLuminance === null || backgroundLuminance === null) return 1;
  const lighter = Math.max(foregroundLuminance, backgroundLuminance);
  const darker = Math.min(foregroundLuminance, backgroundLuminance);
  return (lighter + 0.05) / (darker + 0.05);
}

function accessibleText(preferred: string, backgrounds: string[], minimum = 4.5): string {
  if (backgrounds.every(bg => contrastRatio(over(preferred, bg), bg) >= minimum)) return preferred;
  const candidates = ['#ffffff', '#101114'];
  return candidates.sort((left, right) => (
    Math.min(...backgrounds.map(background => contrastRatio(right, background)))
      - Math.min(...backgrounds.map(background => contrastRatio(left, background)))
  ))[0];
}

export function ensureAccessiblePalette(palette: ThemeColorPalette, isDark = true): ThemeColorPalette {
  const bg = over(palette.bg, isDark ? dark.bg : light.bg);
  const surface = over(palette.surface, bg);
  const text = accessibleText(palette.text, [bg, surface]);
  const subtext = accessibleText(palette.subtext, [bg, surface]);
  // Translucent legacy borders describe quiet surface separators, not text or
  // focus indicators. Preserve those overlays rather than treating an rgba
  // value as failed hex parsing and turning every separator solid white.
  const border = !parseHex(palette.border) || contrastRatio(palette.border, surface) >= 3
    ? palette.border
    : accessibleText(palette.border, [surface], 3);
  return { ...palette, text, subtext, border };
}

function contrastText(color: string): string {
  const dark = contrastRatio('#07141b', color);
  const light = contrastRatio('#ffffff', color);
  // Mid-tone accents can fall in the gap between off-black and white.
  // Pure black closes that gap without changing the user's saved accent.
  if (Math.max(dark, light) < 4.5) return '#000000';
  return dark > light ? '#07141b' : '#ffffff';
}

function themeVariables(p: ThemeColorPalette, isDark: boolean) {
  return {
    '--color-app-canvas': p.bg,
    '--color-app-sidebar': `color-mix(in srgb, ${p.surface} 90%, ${p.bg})`,
    '--color-app-surface': p.surface,
    '--color-app-surface-raised': `color-mix(in srgb, ${p.surface} 94%, ${p.text})`,
    '--color-app-surface-sunken': `color-mix(in srgb, ${p.bg} 88%, #000000)`,
    '--color-app-accent': p.primary,
    '--color-app-accent-hover': `color-mix(in srgb, ${p.primary} 86%, ${p.text})`,
    '--color-app-accent-soft': `color-mix(in srgb, ${p.primary} 15%, transparent)`,
    '--color-app-accent-contrast': contrastText(over(p.primary, over(p.surface, over(p.bg, isDark ? dark.bg : light.bg)))),
    '--color-app-text': p.text,
    '--color-app-text-secondary': p.subtext,
    '--color-app-text-tertiary': `color-mix(in srgb, ${p.subtext} 72%, transparent)`,
    '--color-app-border-subtle': `color-mix(in srgb, ${p.border} 62%, transparent)`,
    '--color-app-border': p.border,
    '--color-app-border-strong': `color-mix(in srgb, ${p.border} 72%, ${p.text})`,
    '--color-app-hover': p.hover,
    '--color-app-selected': `color-mix(in srgb, ${p.primary} 12%, transparent)`,
    '--color-app-overlay': `rgba(6, 7, 10, ${isDark ? '0.66' : '0.42'})`,
    '--color-telegram-bg': p.bg,
    '--color-telegram-surface': p.surface,
    '--color-telegram-primary': p.primary,
    '--color-telegram-secondary': p.secondary,
    '--color-telegram-text': p.text,
    '--color-telegram-subtext': p.subtext,
    '--color-telegram-border': p.border,
    '--color-telegram-hover': p.hover,
    '--color-telegram-glass-bg': isDark ? p.surface : '#ffffff',
    '--color-telegram-glass-border': isDark ? '#ffffff' : '#000000',
  };
}

const CUSTOM_THEME_VARS = Object.keys(themeVariables(dark, true));

export function applyTheme(theme: CustomTheme): void {
  const root = document.documentElement;
  document.getElementById(STYLE_ID)?.remove();
  root.classList.add('custom-theme');
  root.classList.toggle('dark', theme.isDark);
  root.classList.toggle('light', !theme.isDark);
  const palette = sanitizePalette(theme.palette, theme.isDark);
  const p = ensureAccessiblePalette(palette, theme.isDark);
  root.dataset.themeContrastAdjusted = String(p.text !== palette.text || p.subtext !== palette.subtext || p.border !== palette.border);
  for (const [name, value] of Object.entries(themeVariables(p, theme.isDark))) {
    root.style.setProperty(name, value);
  }
}

export function removeCustomTheme(): void {
  const root = document.documentElement;
  root.classList.remove('custom-theme');
  delete root.dataset.themeContrastAdjusted;
  for (const name of CUSTOM_THEME_VARS) root.style.removeProperty(name);
  document.getElementById(STYLE_ID)?.remove();
}

/** Generate a unique ID for user-created themes. */
export function generateThemeId(): string {
  return `custom-${Date.now()}-${Math.random().toString(36).slice(2, 8)}`;
}
