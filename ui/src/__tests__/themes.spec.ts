import { afterEach, beforeEach, describe, expect, it } from 'vitest';
import { createPinia, setActivePinia } from 'pinia';
import {
  APPEARANCE_STORAGE_KEY,
  applyAppearanceToDom,
  DEFAULT_APPEARANCE,
  loadSavedAppearance,
  THEME_PRESETS,
  type ThemePresetId,
} from '@/lib/themes';
import { useAppearanceStore } from '@/stores/appearance';

describe('Modernist Obi Theme Engine', () => {
  beforeEach(() => {
    window.localStorage.clear();
    document.documentElement.removeAttribute('data-preset');
    document.documentElement.removeAttribute('data-mode');
    document.documentElement.removeAttribute('data-radius');
    setActivePinia(createPinia());
  });

  afterEach(() => {
    window.localStorage.clear();
  });

  it('defaults to indigo dark sharp and applies DOM attributes', () => {
    const store = useAppearanceStore();
    expect(store.preset).toBe('indigo');
    expect(store.colorMode).toBe('dark');
    expect(store.resolvedMode).toBe('dark');
    expect(store.radius).toBe('sharp');

    expect(document.documentElement.getAttribute('data-preset')).toBe('indigo');
    expect(document.documentElement.getAttribute('data-mode')).toBe('dark');
    expect(document.documentElement.getAttribute('data-radius')).toBe('sharp');
  });

  it('applies all 5 presets in both dark and light modes', async () => {
    const store = useAppearanceStore();
    const ids: ThemePresetId[] = ['indigo', 'cobalt', 'gallery', 'brass', 'teal'];
    expect(THEME_PRESETS.map((p) => p.id)).toEqual(ids);

    for (const id of ids) {
      await store.setPreset(id, false);
      await store.setColorMode('dark', false);
      expect(document.documentElement.getAttribute('data-preset')).toBe(id);
      expect(document.documentElement.getAttribute('data-mode')).toBe('dark');
      expect(document.documentElement.style.colorScheme).toBe('dark');

      await store.setColorMode('light', false);
      expect(document.documentElement.getAttribute('data-preset')).toBe(id);
      expect(document.documentElement.getAttribute('data-mode')).toBe('light');
      expect(document.documentElement.style.colorScheme).toBe('light');
    }
  });

  it('resolves system color mode from OS preference', () => {
    expect(applyAppearanceToDom({ preset: 'cobalt', colorMode: 'system', radius: 'subtle' }, true)).toBe('dark');
    expect(document.documentElement.getAttribute('data-mode')).toBe('dark');

    expect(applyAppearanceToDom({ preset: 'cobalt', colorMode: 'system', radius: 'subtle' }, false)).toBe('light');
    expect(document.documentElement.getAttribute('data-mode')).toBe('light');
  });

  it('persists radius and preset preferences to localStorage and resets cleanly', async () => {
    const store = useAppearanceStore();
    await store.setPreset('brass', false);
    await store.setColorMode('light', false);
    await store.setRadius('soft', false);

    expect(document.documentElement.getAttribute('data-radius')).toBe('soft');
    const saved = loadSavedAppearance();
    expect(saved.preset).toBe('brass');
    expect(saved.colorMode).toBe('light');
    expect(saved.radius).toBe('soft');

    await store.resetDefaults(false);
    expect(store.preset).toBe(DEFAULT_APPEARANCE.preset);
    expect(store.colorMode).toBe(DEFAULT_APPEARANCE.colorMode);
    expect(store.radius).toBe(DEFAULT_APPEARANCE.radius);
    expect(JSON.parse(window.localStorage.getItem(APPEARANCE_STORAGE_KEY) || '{}').preset).toBe('indigo');
  });
});
