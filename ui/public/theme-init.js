/*
 * Pre-paint appearance bootstrap (external file so the strict CSP `script-src 'self'`
 * allows it). Applies the saved preset / color mode / radius before Vue mounts.
 * Keep in sync with ui/src/lib/themes.ts (STORAGE_KEY + allowed values).
 */
(function () {
  var STORAGE_KEY = 'marquee.appearance.v2';
  var PRESETS = ['ink', 'indigo', 'cobalt', 'gallery', 'brass', 'teal'];
  var MODES = ['dark', 'light', 'system'];
  var RADII = ['sharp', 'subtle', 'soft'];
  var preset = 'ink';
  var colorMode = 'dark';
  var radius = 'sharp';

  try {
    var raw = window.localStorage.getItem(STORAGE_KEY);
    if (raw) {
      var parsed = JSON.parse(raw);
      if (parsed && typeof parsed === 'object') {
        if (PRESETS.indexOf(parsed.preset) !== -1) preset = parsed.preset;
        if (MODES.indexOf(parsed.colorMode) !== -1) colorMode = parsed.colorMode;
        if (RADII.indexOf(parsed.radius) !== -1) radius = parsed.radius;
      }
    }
  } catch (_err) {
    // Ignore malformed storage and keep defaults
  }

  var resolved = colorMode;
  if (colorMode === 'system') {
    var prefersDark =
      typeof window.matchMedia === 'function' && window.matchMedia('(prefers-color-scheme: dark)').matches;
    resolved = prefersDark ? 'dark' : 'light';
  }

  var root = document.documentElement;
  root.setAttribute('data-preset', preset);
  root.setAttribute('data-mode', resolved);
  root.setAttribute('data-radius', radius);
  root.style.colorScheme = resolved;
})();
