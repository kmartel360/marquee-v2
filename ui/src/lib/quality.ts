export interface StanceOption {
  key: 'never' | 'avoid' | 'ignore' | 'prefer' | 'top';
  label: string;
  score: number;
}

export const STANCES: StanceOption[] = [
  { key: 'never', label: 'Never', score: -10000 },
  { key: 'avoid', label: 'Avoid', score: -1000 },
  { key: 'ignore', label: 'Ignore', score: 0 },
  { key: 'prefer', label: 'Prefer', score: 500 },
  { key: 'top', label: 'Top Priority', score: 1800 },
];

export function scoreToStance(score: number): StanceOption['key'] {
  if (score <= -5000) return 'never';
  if (score < 0) return 'avoid';
  if (score === 0) return 'ignore';
  if (score < 1200) return 'prefer';
  return 'top';
}

export const CATEGORY_ORDER = [
  'junk',
  'video_hdr',
  'audio',
  'release_groups',
  'streaming',
  'editions',
  'other',
] as const;

export const CATEGORY_LABELS: Record<string, string> = {
  junk: 'Junk Protection',
  video_hdr: 'Video & HDR',
  audio: 'Audio',
  release_groups: 'Release Groups',
  streaming: 'Streaming Services',
  editions: 'Editions & Cuts',
  other: 'Other Formats',
};

export function qualityDisplayLabel(canonical: string): string {
  switch (canonical) {
    case 'Remux-2160p':
      return '4K Remux';
    case 'Bluray-2160p':
      return '4K Blu-ray';
    case 'WEBDL-2160p':
      return '4K WEB-DL';
    case 'WEBRip-2160p':
      return '4K WEBRip';
    case 'Remux-1080p':
      return '1080p Remux';
    case 'Bluray-1080p':
      return '1080p Blu-ray';
    case 'WEBDL-1080p':
      return '1080p WEB-DL';
    case 'WEBRip-1080p':
      return '1080p WEBRip';
    case 'Bluray-720p':
      return '720p Blu-ray';
    case 'WEBDL-720p':
      return '720p WEB-DL';
    case 'WEBRip-720p':
      return '720p WEBRip';
    case 'HDTV-1080p':
      return '1080p HDTV';
    case 'HDTV-720p':
      return '720p HDTV';
    case 'SD':
      return 'SD / DVD';
    case 'Telesync':
      return 'Telesync / Screener';
    case 'CAM':
      return 'CAM / Workprint';
    default:
      return canonical;
  }
}

export function qualityProfileOptionLabel(profile: {
  name: string;
  mode?: string | null;
}): string {
  const modeLabel = profile.mode === 'simple' ? 'Simple' : 'Advanced';
  return `${profile.name} (${modeLabel})`;
}

export function formatSizeFromMbMin(mbPerMin: number | null | undefined, mins: number): string {
  if (mbPerMin === null || mbPerMin === undefined) return 'Unlimited';
  const totalMb = mbPerMin * mins;
  if (totalMb >= 1024) {
    return `${(totalMb / 1024).toFixed(1)} GB`;
  }
  return `${Math.round(totalMb)} MB`;
}
