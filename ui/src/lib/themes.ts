export type ThemePresetId = 'ink' | 'indigo' | 'cobalt' | 'gallery' | 'brass' | 'teal';
export type ColorMode = 'dark' | 'light' | 'system';
export type ResolvedColorMode = 'dark' | 'light';
export type CornerRadius = 'sharp' | 'subtle' | 'soft';

export interface AppearancePreferences {
  preset: ThemePresetId;
  colorMode: ColorMode;
  radius: CornerRadius;
  locale: string;
}

export interface ThemeSwatchTokens {
  bg: string;
  rail: string;
  card: string;
  obi: string;
  accent: string;
  border: string;
}

export interface ThemePresetDefinition {
  id: ThemePresetId;
  isDefault?: boolean;
  nameKey: string;
  descKey: string;
  dark: ThemeSwatchTokens;
  light: ThemeSwatchTokens;
}

export interface CornerRadiusDefinition {
  id: CornerRadius;
  px: string;
  labelKey: string;
  valueKey: string;
}

export const APPEARANCE_STORAGE_KEY = 'marquee.appearance.v2';

export const DEFAULT_APPEARANCE: AppearancePreferences = {
  preset: 'ink',
  colorMode: 'dark',
  radius: 'sharp',
  locale: 'auto',
};

export const THEME_PRESETS: ThemePresetDefinition[] = [
  {
    id: 'ink',
    isDefault: true,
    nameKey: 'appearance.presets.items.ink.name',
    descKey: 'appearance.presets.items.ink.desc',
    dark: {
      bg: '#111720',
      rail: '#1B2430',
      card: '#171F2B',
      obi: '#1F2937',
      accent: '#8A9AAE',
      border: '#2C3747',
    },
    light: {
      bg: '#F6F7F9',
      rail: '#1B2430',
      card: '#FFFFFF',
      obi: '#FAFBFC',
      accent: '#1B2430',
      border: '#D8DEE6',
    },
  },
  {
    id: 'indigo',
    nameKey: 'appearance.presets.items.indigo.name',
    descKey: 'appearance.presets.items.indigo.desc',
    dark: {
      bg: '#121316',
      rail: '#151B28',
      card: '#181A1F',
      obi: '#171E2C',
      accent: '#E36F64',
      border: '#282C36',
    },
    light: {
      bg: '#F4F2EC',
      rail: '#171F30',
      card: '#FDFCF9',
      obi: '#EAE9E4',
      accent: '#BD372A',
      border: '#DAD6CC',
    },
  },
  {
    id: 'cobalt',
    nameKey: 'appearance.presets.items.cobalt.name',
    descKey: 'appearance.presets.items.cobalt.desc',
    dark: {
      bg: '#0E1117',
      rail: '#141A26',
      card: '#141821',
      obi: '#181F2E',
      accent: '#5E8FEF',
      border: '#242C3D',
    },
    light: {
      bg: '#F6F7FA',
      rail: '#151D2E',
      card: '#FFFFFF',
      obi: '#EEF1F7',
      accent: '#3064E0',
      border: '#DCE2EE',
    },
  },
  {
    id: 'gallery',
    nameKey: 'appearance.presets.items.gallery.name',
    descKey: 'appearance.presets.items.gallery.desc',
    dark: {
      bg: '#131312',
      rail: '#191817',
      card: '#1A1918',
      obi: '#1F1E1C',
      accent: '#E16F65',
      border: '#2D2B28',
    },
    light: {
      bg: '#F4F2EC',
      rail: '#EAE6DC',
      card: '#FDFCF9',
      obi: '#EFECE4',
      accent: '#B83428',
      border: '#DBD6C9',
    },
  },
  {
    id: 'brass',
    nameKey: 'appearance.presets.items.brass.name',
    descKey: 'appearance.presets.items.brass.desc',
    dark: {
      bg: '#111315',
      rail: '#161D24',
      card: '#171A1D',
      obi: '#1B2127',
      accent: '#D49A3A',
      border: '#282E35',
    },
    light: {
      bg: '#F6F5F1',
      rail: '#161D24',
      card: '#FFFFFF',
      obi: '#ECEAE3',
      accent: '#8D6017',
      border: '#DDD9CE',
    },
  },
  {
    id: 'teal',
    nameKey: 'appearance.presets.items.teal.name',
    descKey: 'appearance.presets.items.teal.desc',
    dark: {
      bg: '#121416',
      rail: '#0E2226',
      card: '#171A1D',
      obi: '#162428',
      accent: '#2FB37D',
      border: '#243236',
    },
    light: {
      bg: '#F1F2F0',
      rail: '#0E2226',
      card: '#FAFBF9',
      obi: '#E5E8E5',
      accent: '#15764F',
      border: '#D2D8D4',
    },
  },
];

export const CORNER_RADII: CornerRadiusDefinition[] = [
  {
    id: 'sharp',
    px: '2px',
    labelKey: 'appearance.radius.items.sharp.label',
    valueKey: 'appearance.radius.items.sharp.value',
  },
  {
    id: 'subtle',
    px: '6px',
    labelKey: 'appearance.radius.items.subtle.label',
    valueKey: 'appearance.radius.items.subtle.value',
  },
  {
    id: 'soft',
    px: '10px',
    labelKey: 'appearance.radius.items.soft.label',
    valueKey: 'appearance.radius.items.soft.value',
  },
];

export function isThemePresetId(value: unknown): value is ThemePresetId {
  return (
    value === 'ink' ||
    value === 'indigo' ||
    value === 'cobalt' ||
    value === 'gallery' ||
    value === 'brass' ||
    value === 'teal'
  );
}

export function isColorMode(value: unknown): value is ColorMode {
  return value === 'dark' || value === 'light' || value === 'system';
}

export function isCornerRadius(value: unknown): value is CornerRadius {
  return value === 'sharp' || value === 'subtle' || value === 'soft';
}

export function resolveColorMode(colorMode: ColorMode, systemPrefersDark?: boolean): ResolvedColorMode {
  if (colorMode === 'dark' || colorMode === 'light') {
    return colorMode;
  }
  if (typeof systemPrefersDark === 'boolean') {
    return systemPrefersDark ? 'dark' : 'light';
  }
  if (typeof window !== 'undefined' && typeof window.matchMedia === 'function') {
    return window.matchMedia('(prefers-color-scheme: dark)').matches ? 'dark' : 'light';
  }
  return 'dark';
}

export function normalizeAppearance(raw: unknown): AppearancePreferences {
  if (!raw || typeof raw !== 'object') {
    return { ...DEFAULT_APPEARANCE };
  }
  const obj = raw as Record<string, unknown>;
  return {
    preset: isThemePresetId(obj.preset) ? obj.preset : DEFAULT_APPEARANCE.preset,
    colorMode: isColorMode(obj.colorMode) ? obj.colorMode : DEFAULT_APPEARANCE.colorMode,
    radius: isCornerRadius(obj.radius) ? obj.radius : DEFAULT_APPEARANCE.radius,
    locale: typeof obj.locale === 'string' && obj.locale.trim().length > 0 ? obj.locale.trim() : DEFAULT_APPEARANCE.locale,
  };
}

export function loadSavedAppearance(): AppearancePreferences {
  if (typeof window === 'undefined') {
    return { ...DEFAULT_APPEARANCE };
  }
  try {
    const raw = window.localStorage.getItem(APPEARANCE_STORAGE_KEY);
    if (!raw) return { ...DEFAULT_APPEARANCE };
    return normalizeAppearance(JSON.parse(raw));
  } catch {
    return { ...DEFAULT_APPEARANCE };
  }
}

export function saveAppearanceToStorage(prefs: AppearancePreferences): void {
  if (typeof window === 'undefined') return;
  try {
    const plain: AppearancePreferences = {
      preset: prefs.preset,
      colorMode: prefs.colorMode,
      radius: prefs.radius,
      locale: prefs.locale,
    };
    window.localStorage.setItem(APPEARANCE_STORAGE_KEY, JSON.stringify(plain));
  } catch {
    // Ignore storage quota errors
  }
}

export function applyAppearanceToDom(
  prefs: Pick<AppearancePreferences, 'preset' | 'colorMode' | 'radius'>,
  systemPrefersDark?: boolean,
): ResolvedColorMode {
  const resolved = resolveColorMode(prefs.colorMode, systemPrefersDark);
  if (typeof document !== 'undefined') {
    const root = document.documentElement;
    root.setAttribute('data-preset', prefs.preset);
    root.setAttribute('data-mode', resolved);
    root.setAttribute('data-radius', prefs.radius);
    root.style.colorScheme = resolved;

    const presetDef = THEME_PRESETS.find((p) => p.id === prefs.preset);
    const metaTheme = document.querySelector('meta[name="theme-color"]');
    if (metaTheme && presetDef) {
      metaTheme.setAttribute('content', resolved === 'dark' ? presetDef.dark.bg : presetDef.light.bg);
    }
  }
  return resolved;
}

export function initAppearance(): { prefs: AppearancePreferences; resolvedMode: ResolvedColorMode } {
  const prefs = loadSavedAppearance();
  const resolvedMode = applyAppearanceToDom(prefs);
  return { prefs, resolvedMode };
}
